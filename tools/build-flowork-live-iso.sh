#!/usr/bin/env bash
set -Eeuo pipefail

usage() {
    cat >&2 <<'EOF'
Usage:
  bash tools/build-flowork-live-iso.sh check ROOTFS OUTPUT_DIR
  pkexec bash tools/build-flowork-live-iso.sh build ROOTFS OUTPUT_DIR

Builds a live-installer ISO from an isolated Ubuntu 24.04 root filesystem. It never
snapshots the host root filesystem and refuses to overwrite an existing ISO.
EOF
}

fail() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

if [[ $# -ne 3 ]]; then
    usage
    exit 2
fi

MODE="$1"
ROOTFS="$(realpath -e -- "$2")"
OUTPUT_DIR="$(realpath -m -- "$3")"
WORKSPACE_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
RUNTIME_DIR="${WORKSPACE_ROOT}/sources/flowork-runtime"
WORK_DIR="$(dirname -- "$ROOTFS")"
APPS_DIR="${WORK_DIR}/apps"
ISO_NAME="FloworkOS-24.04-x86_64-Flowork-Installer.iso"
ISO_PATH="${OUTPUT_DIR}/${ISO_NAME}"

[[ "$MODE" == check || "$MODE" == build ]] || {
    usage
    exit 2
}
[[ "$ROOTFS" != / ]] || fail "Refusing to use / as the ISO root filesystem."
[[ -f "${ROOTFS}/etc/os-release" ]] || fail "Root filesystem is missing /etc/os-release."
grep -q '^ID=ubuntu$' "${ROOTFS}/etc/os-release" || fail "Root filesystem is not Ubuntu."
grep -q '^VERSION_CODENAME=noble$' "${ROOTFS}/etc/os-release" || fail "Root filesystem must be Ubuntu 24.04 Noble."
[[ "$ROOTFS" == "${OUTPUT_DIR}/work/rootfs-noble" ]] || fail "Root filesystem must be ${OUTPUT_DIR}/work/rootfs-noble."
[[ -d "$RUNTIME_DIR" ]] || fail "Flowork runtime payload is missing: ${RUNTIME_DIR}"
[[ -x "${RUNTIME_DIR}/tools/stage-iso-root.sh" ]] || fail "Runtime staging script is missing or not executable."
[[ -x "${RUNTIME_DIR}/tools/validate-iso-root.sh" ]] || fail "Runtime validator is missing or not executable."

for tool in chroot find install mount mountpoint mksquashfs realpath sha256sum sort systemctl umount xorriso; do
    command -v "$tool" >/dev/null 2>&1 || fail "Required host tool is missing: ${tool}"
done

for required in \
    "${RUNTIME_DIR}/iso-builder/boot-skeleton/isolinux/isolinux.bin" \
    "${RUNTIME_DIR}/iso-builder/boot-skeleton/boot/grub/efi.img" \
    "${RUNTIME_DIR}/system/profile.d/flowork-session-mode-tty3.sh" \
    "${RUNTIME_DIR}/system/systemd/flowork-tty3-activate.service" \
    "${RUNTIME_DIR}/system/systemd/getty@tty3.service.d/override.conf"
do
    [[ -f "$required" ]] || fail "Required Flowork boot asset is missing: ${required}"
done
for required in \
    "${WORKSPACE_ROOT}/tools/flowork-live-installer/settings.conf" \
    "${WORKSPACE_ROOT}/tools/flowork-live-installer/branding.desc" \
    "${WORKSPACE_ROOT}/tools/flowork-live-installer/flowork-getty-tty3" \
    "${WORKSPACE_ROOT}/tools/flowork-live-installer/flowork-install-system" \
    "${WORKSPACE_ROOT}/tools/flowork-live-installer/flowork-set-hostname" \
    "${WORKSPACE_ROOT}/tools/flowork-live-installer/flowork-hostname.service" \
    "${WORKSPACE_ROOT}/tools/flowork-live-installer/sudoers"
do
    [[ -f "$required" ]] || fail "Required live-installer asset is missing: ${required}"
done

mapfile -t CODE_PACKAGES < <(find "$APPS_DIR" -maxdepth 1 -type f -name 'code_*_amd64.deb' -print | sort)
mapfile -t CHROME_PACKAGES < <(find "$APPS_DIR" -maxdepth 1 -type f -name 'google-chrome-stable_*_amd64.deb' -print | sort)
[[ ${#CODE_PACKAGES[@]} -eq 1 ]] || fail "Expected one official VS Code package in ${APPS_DIR}."
[[ ${#CHROME_PACKAGES[@]} -eq 1 ]] || fail "Expected one official Google Chrome package in ${APPS_DIR}."
[[ "$(dpkg-deb -f "${CODE_PACKAGES[0]}" Package)" == code ]] || fail "Unexpected VS Code package identity."
[[ "$(dpkg-deb -f "${CHROME_PACKAGES[0]}" Package)" == google-chrome-stable ]] || fail "Unexpected Chrome package identity."

if [[ "$MODE" == check ]]; then
    printf 'Ubuntu base: %s\n' "$(grep '^PRETTY_NAME=' "${ROOTFS}/etc/os-release" | cut -d= -f2-)"
    printf 'Flowork runtime: %s\n' "$RUNTIME_DIR"
    printf 'VS Code package: %s\n' "${CODE_PACKAGES[0]}"
    printf 'Chrome package: %s\n' "${CHROME_PACKAGES[0]}"
    printf 'ISO output: %s\n' "$ISO_PATH"
    exit 0
fi

[[ ${EUID} -eq 0 ]] || fail "Run build mode through pkexec so rootfs ownership and ISO permissions are preserved."
[[ ${PKEXEC_UID:-} =~ ^[0-9]+$ ]] || fail "Run this command through pkexec; do not run it as a root login."
[[ -d "$OUTPUT_DIR" ]] || fail "Output directory does not exist: ${OUTPUT_DIR}"
[[ ! -e "$ISO_PATH" ]] || fail "Refusing to overwrite existing ISO: ${ISO_PATH}"
[[ ! -e "${ISO_PATH}.sha256" ]] || fail "Refusing to overwrite existing checksum: ${ISO_PATH}.sha256"
[[ ! -e "${WORK_DIR}/iso-root" ]] || fail "Refusing to overwrite existing ISO staging directory: ${WORK_DIR}/iso-root"

BUILD_USER="$(getent passwd "$PKEXEC_UID" | cut -d: -f1)"
BUILD_HOME="$(getent passwd "$PKEXEC_UID" | cut -d: -f6)"
[[ -n "$BUILD_USER" && -d "$BUILD_HOME" ]] || fail "Could not resolve the requesting user's home directory."
[[ "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-iso-build" ]] || fail "Output must be the dedicated Downloads/flowork-iso-build directory."

for mount_dir in dev dev/pts proc sys; do
    mountpoint -q "${ROOTFS}/${mount_dir}" && fail "Rootfs mountpoint is already active: ${ROOTFS}/${mount_dir}"
done

POLICY_FILE="${ROOTFS}/usr/sbin/policy-rc.d"
[[ ! -e "$POLICY_FILE" ]] || fail "Refusing to replace an existing policy-rc.d in the rootfs."
POLICY_CREATED=0
ISO_ROOT="${WORK_DIR}/iso-root"

cleanup_mounts() {
    set +e
    umount -R "${ROOTFS}/sys" 2>/dev/null
    umount "${ROOTFS}/proc" 2>/dev/null
    umount "${ROOTFS}/dev/pts" 2>/dev/null
    umount "${ROOTFS}/dev" 2>/dev/null
    if [[ "$POLICY_CREATED" -eq 1 ]]; then
        rm -f -- "$POLICY_FILE"
    fi
}
trap cleanup_mounts EXIT

mkdir -p "${ROOTFS}/dev/pts" "${ROOTFS}/proc" "${ROOTFS}/sys"
mount --bind /dev "${ROOTFS}/dev"
mount --bind /dev/pts "${ROOTFS}/dev/pts"
mount -t proc proc "${ROOTFS}/proc"
mount --rbind /sys "${ROOTFS}/sys"
mount --make-rslave "${ROOTFS}/sys"

cat > "${ROOTFS}/etc/apt/sources.list" <<'EOF'
deb https://archive.ubuntu.com/ubuntu noble main restricted universe multiverse
deb https://archive.ubuntu.com/ubuntu noble-updates main restricted universe multiverse
deb https://security.ubuntu.com/ubuntu noble-security main restricted universe multiverse
EOF
cp --remove-destination /etc/resolv.conf "${ROOTFS}/etc/resolv.conf"
printf '#!/bin/sh\nexit 101\n' > "$POLICY_FILE"
chmod 0755 "$POLICY_FILE"
POLICY_CREATED=1

printf 'Refreshing Ubuntu package indexes in the isolated rootfs...\n'
chroot "$ROOTFS" /usr/bin/env DEBIAN_FRONTEND=noninteractive apt-get update

BASE_PACKAGES=(
    alacritty alsa-utils ca-certificates curl dbus-user-session desktop-file-utils
    btrfs-progs calamares calamares-settings-ubuntu-common console-setup cryptsetup
    dosfstools e2fsprogs
    efibootmgr ffmpeg file fonts-dejavu-core fonts-inter grim grub-efi-amd64-bin
    grub-efi-amd64-signed grub-pc-bin initramfs-tools iproute2 kbd libegl1
    libatomic1 libbrotli1 libbz2-1.0 libcap2 libdrm2 libevdev2 libexpat1 libffi8
    libfontconfig1 libfreetype6 libgbm1 libgl1-mesa-dri libgles2 libglib2.0-0t64
    libgomp1 libgudev-1.0-0 libinput10 libmtdev1 libpng16-16t64 libpwquality1
    libseat1 libstdc++6
    libwayland-client0 libwayland-server0 libwacom9 libxkbcommon0 libzstd1
    linux-firmware linux-image-generic lvm2
    live-boot live-config live-config-systemd locales mesa-vulkan-drivers plymouth plymouth-themes
    network-manager os-prober pipewire pipewire-pulse policykit-1 polkitd procps python3
    python3-numpy python3-pil python3-psutil python3-requests seatd shared-mime-info
    qtwayland5 shim-signed sudo systemd systemd-resolved systemd-sysv udisks2 udev
    wireplumber wl-clipboard wpasupplicant xdg-utils xfsprogs
)

printf 'Installing the live desktop, installer, and kernel packages...\n'
chroot "$ROOTFS" /usr/bin/env DEBIAN_FRONTEND=noninteractive apt-get install \
    -y --no-install-recommends "${BASE_PACKAGES[@]}"

mkdir -p "${ROOTFS}/var/tmp/flowork-apps"
for package in "${CODE_PACKAGES[@]}" "${CHROME_PACKAGES[@]}"; do
    install -m 0644 -- "$package" "${ROOTFS}/var/tmp/flowork-apps/$(basename -- "$package")"
done
chroot "$ROOTFS" /bin/sh -ec \
    'DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends /var/tmp/flowork-apps/*.deb'
rm -f -- "${ROOTFS}/var/tmp/flowork-apps/$(basename -- "${CODE_PACKAGES[0]}")" \
    "${ROOTFS}/var/tmp/flowork-apps/$(basename -- "${CHROME_PACKAGES[0]}")"
rmdir "${ROOTFS}/var/tmp/flowork-apps"

printf 'Staging the Flowork runtime payload...\n'
"${RUNTIME_DIR}/tools/stage-iso-root.sh" "$ROOTFS"

for command_name in mrflow-terminal mrflow-session.sh; do
    link="${ROOTFS}/usr/local/bin/${command_name}"
    [[ ! -e "$link" && ! -L "$link" ]] || fail "Refusing to replace existing runtime command: ${link}"
    ln -s "/opt/floworkos/bin/${command_name}" "$link"
done

install -D -m 0644 "${RUNTIME_DIR}/system/systemd/flowork-tty3-activate.service" \
    "${ROOTFS}/etc/systemd/system/flowork-tty3-activate.service"
install -D -m 0644 "${RUNTIME_DIR}/system/systemd/getty@tty3.service.d/override.conf" \
    "${ROOTFS}/etc/systemd/system/getty@tty3.service.d/override.conf"
install -D -m 0644 "${RUNTIME_DIR}/system/profile.d/flowork-session-mode-tty3.sh" \
    "${ROOTFS}/etc/profile.d/flowork-session-mode-tty3.sh"
install -D -m 0755 "${WORKSPACE_ROOT}/tools/flowork-live-installer/flowork-getty-tty3" \
    "${ROOTFS}/usr/local/sbin/flowork-getty-tty3"
install -D -m 0755 "${WORKSPACE_ROOT}/tools/flowork-live-installer/flowork-install-system" \
    "${ROOTFS}/usr/local/sbin/flowork-install-system"
install -D -m 0755 "${WORKSPACE_ROOT}/tools/flowork-live-installer/flowork-set-hostname" \
    "${ROOTFS}/usr/local/sbin/flowork-set-hostname"
install -D -m 0440 "${WORKSPACE_ROOT}/tools/flowork-live-installer/sudoers" \
    "${ROOTFS}/etc/sudoers.d/flowork-live-installer"
chroot "$ROOTFS" /usr/sbin/visudo -c -f /etc/sudoers.d/flowork-live-installer
cat > "${ROOTFS}/etc/polkit-1/rules.d/49-flowork-mrflow-nopasswd.rules" <<'EOF'
polkit.addRule(function(action, subject) {
    if (subject.isInGroup("mrflow") || subject.user == "mrflow") {
        return polkit.Result.YES;
    }
});
EOF
chmod 0644 "${ROOTFS}/etc/polkit-1/rules.d/49-flowork-mrflow-nopasswd.rules"

CALAMARES_DIR="${ROOTFS}/etc/calamares"
install -D -m 0644 "${WORKSPACE_ROOT}/tools/flowork-live-installer/settings.conf" \
    "${CALAMARES_DIR}/settings.conf"
install -D -m 0644 "${WORKSPACE_ROOT}/tools/flowork-live-installer/branding.desc" \
    "${CALAMARES_DIR}/branding/flowork/branding.desc"
for module_config in \
    bootloader.conf \
    locale.conf \
    partition.conf \
    removeuser.conf \
    unpackfs.conf \
    users.conf
do
    install -D -m 0644 "${WORKSPACE_ROOT}/tools/flowork-live-installer/modules/${module_config}" \
        "${CALAMARES_DIR}/modules/${module_config}"
done

for group in adm audio input netdev plugdev render sudo video; do
    chroot "$ROOTFS" /usr/sbin/groupadd --force "$group"
done
if ! chroot "$ROOTFS" /usr/bin/id mrflow >/dev/null 2>&1; then
    chroot "$ROOTFS" /usr/sbin/useradd --create-home --uid 1000 --shell /bin/bash \
        --groups adm,audio,input,netdev,plugdev,render,sudo,video mrflow
fi
[[ "$(chroot "$ROOTFS" /usr/bin/id -u mrflow)" == 1000 ]] || fail "The live user must have UID 1000."
install -D -m 0644 /dev/null "${ROOTFS}/var/lib/systemd/linger/mrflow"
chroot "$ROOTFS" /usr/bin/passwd --lock mrflow

APP_DIR="${ROOTFS}/usr/share/applications"
install -d "$APP_DIR"
for app in google-chrome.desktop code.desktop mrflow-agent.desktop mrflow-cli.desktop mrflow-router.desktop 9router.desktop; do
    install -m 0644 "${RUNTIME_DIR}/apps/${app}" "${APP_DIR}/${app}"
done
chroot "$ROOTFS" /usr/bin/desktop-file-validate \
    /usr/share/applications/google-chrome.desktop \
    /usr/share/applications/code.desktop \
    /usr/share/applications/mrflow-agent.desktop \
    /usr/share/applications/mrflow-cli.desktop \
    /usr/share/applications/mrflow-router.desktop \
    /usr/share/applications/9router.desktop
for command_path in \
    /usr/bin/google-chrome-stable \
    /usr/share/code/code \
    /usr/bin/calamares \
    /usr/local/bin/mrflow \
    /usr/local/bin/mrflow-terminal \
    /usr/local/bin/mrflow-session.sh \
    /usr/local/bin/mrflow-router \
    /usr/bin/alacritty \
    /usr/bin/xdg-open
do
    chroot "$ROOTFS" /usr/bin/test -x "$command_path" ||
        fail "Desktop application command is missing or not executable: ${command_path}"
done
chroot "$ROOTFS" /usr/bin/test -f \
    /usr/lib/x86_64-linux-gnu/qt5/plugins/platforms/libqwayland-egl.so ||
    fail "Qt Wayland EGL platform plugin is missing."
"${RUNTIME_DIR}/tools/validate-iso-root.sh" "$ROOTFS"
install -d "${ROOTFS}/usr/local/share/fonts/flowork"
find "${RUNTIME_DIR}/theme/fonts" -maxdepth 1 -type f \( -name '*.ttf' -o -name '*.otf' \) \
    -exec install -m 0644 -t "${ROOTFS}/usr/local/share/fonts/flowork" -- {} +

USER_WANTS="${ROOTFS}/etc/systemd/user/default.target.wants"
install -d "$USER_WANTS"
for unit in \
    flowork-active-triggers.service \
    flowork-neural-bus.service \
    flowork-sysd.service \
    flowork-edits.service \
    flowfs-indexer.service \
    mrflow-router.service \
    9router.service
do
    unit_file="${ROOTFS}/etc/systemd/user/${unit}"
    [[ -f "$unit_file" ]] || fail "Required Flowork user service is missing: ${unit}"
    ln -s "../${unit}" "${USER_WANTS}/${unit}"
done
for unit in mrflow-router.service 9router.service; do
    [[ -L "${USER_WANTS}/${unit}" ]] ||
        fail "Required boot-start user service is not enabled: ${unit}"
done
[[ -f "${ROOTFS}/var/lib/systemd/linger/mrflow" ]] ||
    fail "The mrflow user must be configured for boot-time service startup."

systemctl --root="$ROOTFS" set-default multi-user.target
install -D -m 0644 "${WORKSPACE_ROOT}/tools/flowork-live-installer/flowork-hostname.service" \
    "${ROOTFS}/etc/systemd/system/flowork-hostname.service"
systemctl --root="$ROOTFS" enable NetworkManager.service systemd-resolved.service \
    getty@tty3.service flowork-tty3-activate.service flowork-hostname.service
GRUB_DEFAULTS="${ROOTFS}/etc/default/grub"
[[ -f "$GRUB_DEFAULTS" ]] || fail "GRUB defaults file is missing."
if grep -q '^GRUB_CMDLINE_LINUX_DEFAULT=' "$GRUB_DEFAULTS"; then
    sed -i '/^GRUB_CMDLINE_LINUX_DEFAULT=/c\GRUB_CMDLINE_LINUX_DEFAULT="quiet flowork.session=smithay-tty3"' \
        "$GRUB_DEFAULTS"
else
    printf 'GRUB_CMDLINE_LINUX_DEFAULT="quiet flowork.session=smithay-tty3"\n' >> "$GRUB_DEFAULTS"
fi
rm -f -- "${ROOTFS}/etc/resolv.conf"
ln -s /run/systemd/resolve/stub-resolv.conf "${ROOTFS}/etc/resolv.conf"
printf 'floworkos\n' > "${ROOTFS}/etc/hostname"
printf '127.0.0.1 localhost\n127.0.1.1 floworkos\n' > "${ROOTFS}/etc/hosts"
printf 'squashfs\noverlay\nloop\niso9660\nvirtio_gpu\n' > "${ROOTFS}/etc/initramfs-tools/modules"
install -d "${ROOTFS}/usr/share/plymouth/themes/flowork-cyber"
cp -a "${WORKSPACE_ROOT}/sources/flowork-theme/theme/plymouth/flowork-cyber/." \
    "${ROOTFS}/usr/share/plymouth/themes/flowork-cyber/"
chroot "$ROOTFS" /usr/bin/update-alternatives --install \
    /usr/share/plymouth/themes/default.plymouth default.plymouth \
    /usr/share/plymouth/themes/flowork-cyber/flowork-cyber.plymouth 500
chroot "$ROOTFS" /usr/bin/update-alternatives --set default.plymouth \
    /usr/share/plymouth/themes/flowork-cyber/flowork-cyber.plymouth
chroot "$ROOTFS" /usr/bin/env DEBIAN_FRONTEND=noninteractive update-initramfs -u -k all

KERNEL_IMAGE="$(find "${ROOTFS}/boot" -maxdepth 1 -type f -name 'vmlinuz-*' -print | sort -V | tail -n 1)"
INITRD_IMAGE="$(find "${ROOTFS}/boot" -maxdepth 1 -type f -name 'initrd.img-*' -print | sort -V | tail -n 1)"
[[ -n "$KERNEL_IMAGE" && -n "$INITRD_IMAGE" ]] || fail "Ubuntu kernel or initramfs is missing."
KERNEL_VERSION="${KERNEL_IMAGE##*/vmlinuz-}"
for module in squashfs overlay loop isofs; do
    chroot "$ROOTFS" /sbin/modinfo -k "$KERNEL_VERSION" "$module" >/dev/null \
        || fail "Ubuntu kernel is missing the ${module} live-boot module."
done

mkdir -p "${ROOTFS}/opt/floworkos/workspace"
install -m 0644 "${WORKSPACE_ROOT}/README.md" "${ROOTFS}/opt/floworkos/workspace/README.md"
install -m 0644 "${WORKSPACE_ROOT}/ARCHITECT.md" "${ROOTFS}/opt/floworkos/workspace/ARCHITECT.md"
chroot "$ROOTFS" /usr/bin/env DEBIAN_FRONTEND=noninteractive apt-get clean
rm -f -- "$POLICY_FILE"
POLICY_CREATED=0
cleanup_mounts
trap - EXIT

mkdir "$ISO_ROOT"
cp -a "${RUNTIME_DIR}/iso-builder/boot-skeleton/." "$ISO_ROOT/"
mkdir -p "${ISO_ROOT}/live"
install -m 0644 "$KERNEL_IMAGE" "${ISO_ROOT}/live/vmlinuz"
install -m 0644 "$INITRD_IMAGE" "${ISO_ROOT}/live/initrd.img"

cat > "${ISO_ROOT}/boot/grub/grub.cfg" <<'EOF'
set default=flowork-smithay-tty3
set timeout=8
insmod part_gpt
insmod part_msdos
insmod iso9660
insmod fat
insmod ext2
insmod search
insmod search_fs_file
insmod search_label
insmod all_video
insmod gfxterm
insmod font
insmod png

if [ -z "$root" ] || ! [ -f ($root)/live/vmlinuz ]; then
    search --no-floppy --set=root --file /live/vmlinuz
fi
if [ -z "$root" ] || ! [ -f ($root)/live/vmlinuz ]; then
    search --no-floppy --set=root --label "FLOWORK_OS"
fi

if [ -f ($root)/boot/grub/fonts/unicode.pf2 ]; then
    loadfont ($root)/boot/grub/fonts/unicode.pf2
    set gfxmode=auto
    terminal_output gfxterm
elif [ -f ($root)/EFI/BOOT/fonts/unicode.pf2 ]; then
    loadfont ($root)/EFI/BOOT/fonts/unicode.pf2
    set gfxmode=auto
    terminal_output gfxterm
fi

menuentry "FloworkOS Live (Ubuntu 24.04 kernel, TTY3)" --id flowork-smithay-tty3 {
    search --no-floppy --set=root --file /live/vmlinuz
    linux /live/vmlinuz boot=live components nofstab username=mrflow hostname=floworkos loglevel=4 systemd.show_status=1 rd.udev.log_level=4 vt.global_cursor_default=0 i8042.nopnp=1 i8042.reset=1 console=tty3 systemd.unit=multi-user.target flowork.session=smithay-tty3 ---
    initrd /live/initrd.img
}

menuentry "FloworkOS Live (TTY3 text recovery)" {
    search --no-floppy --set=root --file /live/vmlinuz
    linux /live/vmlinuz boot=live components nofstab username=mrflow hostname=floworkos nomodeset loglevel=4 rd.udev.log_level=4 i8042.nopnp=1 i8042.reset=1 console=tty3 systemd.unit=multi-user.target ---
    initrd /live/initrd.img
}

menuentry "FloworkOS Installer (live session)" {
    search --no-floppy --set=root --file /live/vmlinuz
    linux /live/vmlinuz boot=live components nofstab username=mrflow hostname=floworkos quiet splash loglevel=3 systemd.show_status=auto rd.udev.log_level=3 vt.global_cursor_default=0 i8042.nopnp=1 i8042.reset=1 console=tty3 systemd.unit=multi-user.target flowork.session=smithay-tty3 ---
    initrd /live/initrd.img
}
EOF
cp "${ISO_ROOT}/boot/grub/grub.cfg" "${ISO_ROOT}/EFI/BOOT/grub.cfg"

cat > "${ISO_ROOT}/isolinux/isolinux.cfg" <<'EOF'
UI vesamenu.c32
PROMPT 0
TIMEOUT 100
MENU TITLE FloworkOS Live — Ubuntu 24.04 base

LABEL smithay-tty3
    MENU LABEL ^FloworkOS Spatial Desktop (TTY3)
    MENU DEFAULT
    KERNEL /live/vmlinuz
    APPEND initrd=/live/initrd.img boot=live components nofstab username=mrflow hostname=floworkos loglevel=4 systemd.show_status=1 rd.udev.log_level=4 vt.global_cursor_default=0 i8042.nopnp=1 i8042.reset=1 console=tty3 systemd.unit=multi-user.target flowork.session=smithay-tty3

LABEL safe
    MENU LABEL FloworkOS Live (TTY3 text recovery)
    KERNEL /live/vmlinuz
    APPEND initrd=/live/initrd.img boot=live components nofstab username=mrflow hostname=floworkos nomodeset loglevel=4 rd.udev.log_level=4 i8042.nopnp=1 i8042.reset=1 console=tty3 systemd.unit=multi-user.target

LABEL install
    MENU LABEL ^FloworkOS Installer (live session)
    KERNEL /live/vmlinuz
    APPEND initrd=/live/initrd.img boot=live components nofstab username=mrflow hostname=floworkos quiet splash loglevel=3 systemd.show_status=auto rd.udev.log_level=3 vt.global_cursor_default=0 i8042.nopnp=1 i8042.reset=1 console=tty3 systemd.unit=multi-user.target flowork.session=smithay-tty3
EOF

printf 'Creating compressed live root filesystem...\n'
mksquashfs "$ROOTFS" "${ISO_ROOT}/live/filesystem.squashfs" \
    -comp xz -b 1048576 -processors "$(nproc)" -noappend

MBR_BIN="/usr/lib/ISOLINUX/isohdpfx.bin"
if [[ ! -f "$MBR_BIN" ]]; then
    MBR_BIN="${ISO_ROOT}/isolinux/isolinux.bin"
fi

printf 'Creating hybrid BIOS/UEFI ISO...\n'
xorriso -as mkisofs \
    -iso-level 3 \
    -full-iso9660-filenames \
    -volid "FLOWORK_OS" \
    -partition_offset 16 \
    -iso_mbr_part_type 0x83 \
    --mbr-force-bootable \
    -eltorito-boot isolinux/isolinux.bin \
    -eltorito-catalog isolinux/boot.cat \
    -no-emul-boot -boot-load-size 4 -boot-info-table \
    -isohybrid-mbr "$MBR_BIN" \
    -eltorito-alt-boot \
    -e boot/grub/efi.img \
    -no-emul-boot \
    -isohybrid-gpt-basdat \
    -output "$ISO_PATH" \
    "$ISO_ROOT"

python3 - "$ISO_PATH" <<'PY'
import sys

with open(sys.argv[1], "r+b") as image:
    image.seek(450)
    image.write(b"\x83")
PY

(cd "$OUTPUT_DIR" && sha256sum "$ISO_NAME" > "${ISO_NAME}.sha256")
chown "$PKEXEC_UID:$(id -g "$BUILD_USER")" "$ISO_PATH" "${ISO_PATH}.sha256"
xorriso -indev "$ISO_PATH" -report_el_torito as_mkisofs >/dev/null

printf 'Live installer ISO created successfully.\n'
printf 'ISO: %s\n' "$ISO_PATH"
printf 'Size: %s\n' "$(du -h "$ISO_PATH" | cut -f1)"
printf 'SHA256: %s\n' "$(awk '{print $1}' "${ISO_PATH}.sha256")"
