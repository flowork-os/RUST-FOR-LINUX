#!/usr/bin/env bash
set -Eeuo pipefail

usage() {
    cat >&2 <<'EOF'
Usage:
  pkexec bash tools/package-flowork-rust-kernel-iso.sh ROOTFS ISO_ROOT KERNEL_BUILD_DIR OUTPUT_DIR

Copies the existing live rootfs, installs a Rust-enabled kernel and matching
modules, then creates a separate BIOS/UEFI ISO without overwriting the source ISO.
EOF
}

fail() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

if [[ $# -ne 4 ]]; then
    usage
    exit 2
fi

SOURCE_ROOTFS="$(realpath -e -- "$1")"
SOURCE_ISO_ROOT="$(realpath -e -- "$2")"
KERNEL_BUILD_DIR="$(realpath -e -- "$3")"
OUTPUT_DIR="$(realpath -m -- "$4")"
WORKSPACE_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
RUNTIME_DIR="${WORKSPACE_ROOT}/sources/flowork-runtime"
ISO_NAME="FloworkOS-24.04-x86_64-Flowork-RustKernel-Installer.iso"
ISO_PATH="${OUTPUT_DIR}/${ISO_NAME}"

[[ ${EUID} -eq 0 ]] || fail "Run this command through pkexec."
[[ ${PKEXEC_UID:-} =~ ^[0-9]+$ ]] || fail "Run this command through pkexec; do not use a root login."
[[ -f "${SOURCE_ROOTFS}/etc/os-release" ]] || fail "Source rootfs is missing /etc/os-release."
grep -q '^ID=ubuntu$' "${SOURCE_ROOTFS}/etc/os-release" || fail "Source rootfs is not Ubuntu."
grep -q '^VERSION_CODENAME=noble$' "${SOURCE_ROOTFS}/etc/os-release" ||
    fail "Source rootfs must be Ubuntu 24.04 Noble."
for required in \
    "${SOURCE_ISO_ROOT}/boot/grub/grub.cfg" \
    "${SOURCE_ISO_ROOT}/EFI/BOOT" \
    "${SOURCE_ISO_ROOT}/isolinux/isolinux.bin" \
    "${WORKSPACE_ROOT}/build/flowork-compositor-drm/release/flowork-compositor" \
    "${WORKSPACE_ROOT}/sources/flowork-slint-preview/target/release/flowork-slint-preview" \
    "${KERNEL_BUILD_DIR}/.config" \
    "${KERNEL_BUILD_DIR}/arch/x86/boot/bzImage" \
    "${KERNEL_BUILD_DIR}/System.map" \
    "${KERNEL_BUILD_DIR}/include/config/kernel.release"
do
    [[ -e "$required" ]] || fail "Required build input is missing: ${required}"
done
[[ -x "${WORKSPACE_ROOT}/build/flowork-compositor-drm/release/flowork-compositor" ]] ||
    fail "Build the compositor before packaging the ISO."
[[ -x "${WORKSPACE_ROOT}/sources/flowork-slint-preview/target/release/flowork-slint-preview" ]] ||
    fail "Build the Slint desktop shell before packaging the ISO."
grep -q '^CONFIG_RUST=y$' "${KERNEL_BUILD_DIR}/.config" ||
    fail "Kernel configuration does not enable CONFIG_RUST."

for tool in awk chown cp cut chroot du getent id install mount mountpoint mksquashfs nproc \
    python3 realpath sha256sum umount xorriso; do
    command -v "$tool" >/dev/null 2>&1 || fail "Required host tool is missing: ${tool}"
done

BUILD_USER="$(getent passwd "$PKEXEC_UID" | cut -d: -f1)"
BUILD_HOME="$(getent passwd "$PKEXEC_UID" | cut -d: -f6)"
[[ -n "$BUILD_USER" && -d "$BUILD_HOME" ]] || fail "Could not resolve the requesting user's home directory."
[[ "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build" ||
    "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-verified" ||
    "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-fixed" ||
    "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-desktop" ||
    "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-desktop-ui" ||
    "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-desktop-ui-fixed" ||
    "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-desktop-ui-fixed2" ||
    "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-desktop-ui-fixed3" ||
    "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-diagnostic" ]] ||
    fail "Output must be a dedicated Flowork Rust ISO build directory under Downloads."
[[ ! -e "$OUTPUT_DIR" ]] || fail "Refusing to overwrite existing output directory: ${OUTPUT_DIR}"

KERNEL_VERSION="$(<"${KERNEL_BUILD_DIR}/include/config/kernel.release")"
[[ "$KERNEL_VERSION" =~ ^[A-Za-z0-9._+-]+$ ]] ||
    fail "Kernel release contains unsupported characters: ${KERNEL_VERSION}"
MODULE_SOURCE="${KERNEL_BUILD_DIR}/lib/modules/${KERNEL_VERSION}"
[[ -d "$MODULE_SOURCE" ]] || fail "Installed kernel modules are missing: ${MODULE_SOURCE}"

WORK_DIR="${OUTPUT_DIR}/work"
ROOTFS="${WORK_DIR}/rootfs-noble"
ISO_ROOT="${WORK_DIR}/iso-root"
mkdir -p "$WORK_DIR"
cp -a "$SOURCE_ROOTFS" "$ROOTFS"

install -d "${ROOTFS}/lib/modules/${KERNEL_VERSION}" "${ROOTFS}/boot"
cp -a "${MODULE_SOURCE}/." "${ROOTFS}/lib/modules/${KERNEL_VERSION}/"
rm -f -- "${ROOTFS}/lib/modules/${KERNEL_VERSION}/build" \
    "${ROOTFS}/lib/modules/${KERNEL_VERSION}/source"
install -m 0644 "${KERNEL_BUILD_DIR}/arch/x86/boot/bzImage" \
    "${ROOTFS}/boot/vmlinuz-${KERNEL_VERSION}"
install -m 0644 "${KERNEL_BUILD_DIR}/System.map" \
    "${ROOTFS}/boot/System.map-${KERNEL_VERSION}"
install -m 0644 "${KERNEL_BUILD_DIR}/.config" \
    "${ROOTFS}/boot/config-${KERNEL_VERSION}"
install -D -m 0644 "${WORKSPACE_ROOT}/README.md" \
    "${ROOTFS}/opt/floworkos/workspace/README.md"
install -D -m 0644 "${WORKSPACE_ROOT}/ARCHITECT.md" \
    "${ROOTFS}/opt/floworkos/workspace/ARCHITECT.md"
install -D -m 0755 "${WORKSPACE_ROOT}/sources/flowork-compositor/flowork-session.sh" \
    "${ROOTFS}/opt/floworkos/engine/flowork-compositor/flowork-session.sh"
install -D -m 0755 "${WORKSPACE_ROOT}/build/flowork-compositor-drm/release/flowork-compositor" \
    "${ROOTFS}/opt/floworkos/engine/flowork-compositor/flowork-compositor"
install -D -m 0755 "${WORKSPACE_ROOT}/sources/flowork-slint-preview/target/release/flowork-slint-preview" \
    "${ROOTFS}/opt/floworkos/engine/flowork-slint-preview/target/release/flowork-slint-preview"
install -D -m 0644 "${RUNTIME_DIR}/system/profile.d/flowork-session-mode-tty3.sh" \
    "${ROOTFS}/etc/profile.d/flowork-session-mode-tty3.sh"
grep -qx 'virtio_gpu' "${ROOTFS}/etc/initramfs-tools/modules" ||
    fail "The live initramfs must include virtio_gpu."

for mount_dir in dev dev/pts proc sys; do
    mountpoint -q "${ROOTFS}/${mount_dir}" && fail "Rootfs mountpoint is already active: ${ROOTFS}/${mount_dir}"
done
mkdir -p "${ROOTFS}/dev/pts" "${ROOTFS}/proc" "${ROOTFS}/sys"

cleanup_mounts() {
    local failed=0
    if mountpoint -q "${ROOTFS}/sys"; then
        umount -R "${ROOTFS}/sys" 2>/dev/null || failed=1
    fi
    if mountpoint -q "${ROOTFS}/proc"; then
        umount "${ROOTFS}/proc" 2>/dev/null || failed=1
    fi
    if mountpoint -q "${ROOTFS}/dev/pts"; then
        umount "${ROOTFS}/dev/pts" 2>/dev/null || failed=1
    fi
    if mountpoint -q "${ROOTFS}/dev"; then
        umount "${ROOTFS}/dev" 2>/dev/null || failed=1
    fi
    if [[ "$failed" -ne 0 ]]; then
        printf 'Error: one or more rootfs bind mounts could not be released.\n' >&2
        return 1
    fi
}
trap cleanup_mounts EXIT

mount --bind /dev "${ROOTFS}/dev"
mount --bind /dev/pts "${ROOTFS}/dev/pts"
mount -t proc proc "${ROOTFS}/proc"
mount --rbind /sys "${ROOTFS}/sys"
mount --make-rslave "${ROOTFS}/sys"
chroot "$ROOTFS" /sbin/depmod -a "$KERNEL_VERSION"
if [[ "$OUTPUT_DIR" == "${BUILD_HOME}/Downloads/flowork-rust-iso-build-diagnostic" ]]; then
    printf 'mrflow:flowork\n' | chroot "$ROOTFS" /usr/sbin/chpasswd
    chroot "$ROOTFS" /usr/bin/passwd -u mrflow
fi
chroot "$ROOTFS" /usr/bin/env DEBIAN_FRONTEND=noninteractive \
    apt-get install -y --no-install-recommends plymouth plymouth-themes
install -d "${ROOTFS}/usr/share/plymouth/themes/flowork-cyber"
cp -a "${WORKSPACE_ROOT}/sources/flowork-theme/theme/plymouth/flowork-cyber/." \
    "${ROOTFS}/usr/share/plymouth/themes/flowork-cyber/"
chroot "$ROOTFS" /usr/bin/update-alternatives --install \
    /usr/share/plymouth/themes/default.plymouth default.plymouth \
    /usr/share/plymouth/themes/flowork-cyber/flowork-cyber.plymouth 500
chroot "$ROOTFS" /usr/bin/update-alternatives --set default.plymouth \
    /usr/share/plymouth/themes/flowork-cyber/flowork-cyber.plymouth
chroot "$ROOTFS" /usr/bin/env DEBIAN_FRONTEND=noninteractive \
    update-initramfs -c -k "$KERNEL_VERSION"
for module in overlay loop isofs virtio_gpu; do
    chroot "$ROOTFS" /sbin/modinfo -k "$KERNEL_VERSION" "$module" >/dev/null ||
        fail "Rust kernel is missing the ${module} live-boot module."
done
[[ -s "${ROOTFS}/boot/initrd.img-${KERNEL_VERSION}" ]] ||
    fail "Matching initramfs was not generated."
cleanup_mounts || fail "Could not release rootfs bind mounts before image creation."
trap - EXIT

mkdir "$ISO_ROOT"
for directory in boot EFI isolinux; do
    cp -a "${SOURCE_ISO_ROOT}/${directory}" "$ISO_ROOT/"
done
mkdir -p "${ISO_ROOT}/live"
install -m 0644 "${ROOTFS}/boot/vmlinuz-${KERNEL_VERSION}" "${ISO_ROOT}/live/vmlinuz"
install -m 0644 "${ROOTFS}/boot/initrd.img-${KERNEL_VERSION}" "${ISO_ROOT}/live/initrd.img"
cat > "${ISO_ROOT}/boot/grub/grub.cfg" <<EOF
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
insmod font
insmod png
insmod all_video
insmod gfxterm

if [ -z "\$root" ] || ! [ -f (\$root)/live/vmlinuz ]; then
    search --no-floppy --set=root --file /live/vmlinuz
fi
if [ -z "\$root" ] || ! [ -f (\$root)/live/vmlinuz ]; then
    search --no-floppy --set=root --label "FLOWORK_OS"
fi

if [ -f (\$root)/boot/grub/fonts/unicode.pf2 ]; then
    loadfont (\$root)/boot/grub/fonts/unicode.pf2
    set gfxmode=auto
    terminal_output gfxterm
elif [ -f (\$root)/EFI/BOOT/fonts/unicode.pf2 ]; then
    loadfont (\$root)/EFI/BOOT/fonts/unicode.pf2
    set gfxmode=auto
    terminal_output gfxterm
fi

menuentry "FloworkOS Live (Linux Rust ${KERNEL_VERSION}, TTY3)" --id flowork-smithay-tty3 {
    search --no-floppy --set=root --file /live/vmlinuz
    linux /live/vmlinuz boot=live components nofstab username=mrflow hostname=floworkos loglevel=4 systemd.show_status=1 rd.udev.log_level=4 vt.global_cursor_default=0 i8042.nopnp=1 i8042.reset=1 console=ttyS0,115200n8 console=tty3 systemd.unit=multi-user.target flowork.session=smithay-tty3 ---
    initrd /live/initrd.img
}

menuentry "FloworkOS Live (TTY3 text recovery)" {
    search --no-floppy --set=root --file /live/vmlinuz
    linux /live/vmlinuz boot=live components nofstab username=mrflow hostname=floworkos nomodeset loglevel=4 rd.udev.log_level=4 i8042.nopnp=1 i8042.reset=1 console=ttyS0,115200n8 console=tty3 systemd.unit=multi-user.target ---
    initrd /live/initrd.img
}

menuentry "FloworkOS Installer (live session)" {
    search --no-floppy --set=root --file /live/vmlinuz
    linux /live/vmlinuz boot=live components nofstab username=mrflow hostname=floworkos quiet splash loglevel=3 systemd.show_status=auto rd.udev.log_level=3 vt.global_cursor_default=0 i8042.nopnp=1 i8042.reset=1 console=ttyS0,115200n8 console=tty3 systemd.unit=multi-user.target flowork.session=smithay-tty3 ---
    initrd /live/initrd.img
}

menuentry "FloworkOS Serial diagnostic (no compositor)" {
    search --no-floppy --set=root --file /live/vmlinuz
    linux /live/vmlinuz boot=live components nofstab username=mrflow hostname=floworkos loglevel=7 systemd.show_status=1 rd.udev.log_level=7 console=ttyS0,115200n8 console=tty3 systemd.unit=multi-user.target ---
    initrd /live/initrd.img
}
EOF
cp "${ISO_ROOT}/boot/grub/grub.cfg" "${ISO_ROOT}/EFI/BOOT/grub.cfg"

cat > "${ISO_ROOT}/isolinux/isolinux.cfg" <<EOF
UI vesamenu.c32
PROMPT 0
TIMEOUT 100
MENU TITLE FloworkOS Live — Linux Rust ${KERNEL_VERSION}

LABEL smithay-tty3
    MENU LABEL ^FloworkOS Rust Desktop (TTY3)
    MENU DEFAULT
    KERNEL /live/vmlinuz
    APPEND initrd=/live/initrd.img boot=live components nofstab username=mrflow hostname=floworkos loglevel=4 systemd.show_status=1 rd.udev.log_level=4 vt.global_cursor_default=0 i8042.nopnp=1 i8042.reset=1 console=ttyS0,115200n8 console=tty3 systemd.unit=multi-user.target flowork.session=smithay-tty3

LABEL safe
    MENU LABEL FloworkOS Live (TTY3 text recovery)
    KERNEL /live/vmlinuz
    APPEND initrd=/live/initrd.img boot=live components nofstab username=mrflow hostname=floworkos nomodeset loglevel=4 rd.udev.log_level=4 i8042.nopnp=1 i8042.reset=1 console=ttyS0,115200n8 console=tty3 systemd.unit=multi-user.target

LABEL install
    MENU LABEL ^FloworkOS Installer (live session)
    KERNEL /live/vmlinuz
    APPEND initrd=/live/initrd.img boot=live components nofstab username=mrflow hostname=floworkos quiet splash loglevel=3 systemd.show_status=auto rd.udev.log_level=3 vt.global_cursor_default=0 i8042.nopnp=1 i8042.reset=1 console=ttyS0,115200n8 console=tty3 systemd.unit=multi-user.target flowork.session=smithay-tty3

LABEL diagnostic
    MENU LABEL FloworkOS Serial diagnostic (no compositor)
    KERNEL /live/vmlinuz
    APPEND initrd=/live/initrd.img boot=live components nofstab username=mrflow hostname=floworkos loglevel=7 systemd.show_status=1 rd.udev.log_level=7 console=ttyS0,115200n8 console=tty3 systemd.unit=multi-user.target
EOF
printf '%s\n' "$KERNEL_VERSION" > "${ISO_ROOT}/live/kernel-release"

printf 'Creating compressed live root filesystem...\n'
mksquashfs "$ROOTFS" "${ISO_ROOT}/live/filesystem.squashfs" \
    -comp xz -b 1048576 -processors "$(nproc)" -noappend

MBR_BIN="/usr/lib/ISOLINUX/isohdpfx.bin"
if [[ ! -f "$MBR_BIN" ]]; then
    MBR_BIN="${ISO_ROOT}/isolinux/isolinux.bin"
fi

printf 'Creating hybrid BIOS/UEFI Rust-kernel ISO...\n'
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

printf 'Rust-kernel live installer ISO created successfully.\n'
printf 'Kernel: %s\n' "$KERNEL_VERSION"
printf 'ISO: %s\n' "$ISO_PATH"
printf 'Size: %s\n' "$(du -h "$ISO_PATH" | cut -d' ' -f1)"
printf 'SHA256: %s\n' "$(awk '{print $1}' "${ISO_PATH}.sha256")"
