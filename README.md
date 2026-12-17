# Flowork Rust Workspace

STRICT CONSTRAINT — ZERO X11 & ZERO GTK:
- Do NOT enable `xwayland` or any X11 features/backends in Smithay, Slint, or wgpu. Pure Wayland / DRM / KMS only.
- Do NOT add any GTK, Qt, or libappindicator dependencies (direct or transitive). All UI (including Polkit dialogs, notifications, and tray menus) must be rendered natively in Slint and communicate purely via D-Bus (`zbus`) or Wayland protocols.

This workspace contains the independent Flowork desktop and ISO project. The
native desktop is built around a Smithay DRM/Wayland compositor and a Slint
shell; the runtime bundle includes MrFlow, Connector, and 9Router. The ISO
desktop application allowlist is Chrome, Visual Studio Code, MrFlow, MrFlow
CLI, Connector, 9Router, and Alacritty.

## Project layout

- `sources/linux-rust-for-linux/` — Linux kernel tree with Rust-for-Linux.
- `sources/smithay/` — Smithay compositor framework.
- `sources/slint/` and `sources/wgpu/` — Slint UI toolkit and wgpu sources.
- `sources/flowork-compositor/` — Flowork Smithay compositor.
- `sources/flowork-slint-preview/` — Slint desktop shell.
- `sources/flowork-theme/slint/` — native Spatial theme tokens used by the shell.
- `sources/flowork-runtime/` — restored from a GitHub Release asset so large
  prebuilt runtime files do not bloat Git history.
- `test-drm-tty1-to-tty2.py` — bounded live DRM test from TTY1 with TTY2
  recovery.
- `tty1.md` — boot-time desktop selection (TTY1/TTY3/TTY7), Chrome profile
  persistence, autologin, and safe TTY switching.
- `test-evidence/` — test logs; the ISO build does not copy this directory.

See [ARCHITECT.md](./ARCHITECT.md) for the architecture specification and
the recorded TTY1 test procedure. At reboot, the GRUB menu lets you choose the
Smithay desktop on TTY1 or TTY3, or the regular desktop on TTY7. See
[tty1.md](./tty1.md) for boot selection, persistent Chrome profile, autologin,
and timed TTY-switch instructions.

## Runtime assets and workspace upload

The prebuilt runtime is stored as `flowork-runtime.tar.zst` on a GitHub Release
tagged `runtime-assets-<sha256-prefix>`. After cloning the source repository,
restore the bundle before running runtime or ISO build commands:

```sh
./restore-runtime-assets.sh
```

Upload workspace changes with the local, ignored `./upload-workspace.sh`
script. It commits and pushes source changes, then publishes the current runtime
bundle as a tagged release asset and updates `runtime-assets.json` with the
release tag and checksum. Files removed from the local runtime are absent from
the next bundle. Keep `REPO` and the uploader script untracked; the PAT in
`REPO` is used only for GitHub authentication.

## TTY1 live desktop test

The test takes over the display for a bounded period, starts the DRM
compositor, Slint shell, Chrome, and VS Code, and automatically returns to the
existing TTY2 desktop. Run it from a **local interactive login on TTY1**, as
the normal user `mrflow`; do not run it from TTY2, SSH, a VS Code terminal, or
with `sudo`.

From the TTY1 login prompt, run the five-minute test:

```sh
python3 /home/mrflow/flowork-rust-workspace/test-drm-tty1-to-tty2.py \
  --confirm --duration-seconds 300 --url about:blank
```

The script performs a non-modesetting DRM preflight, checks that TTY2 is
available as the fallback, and arms an automatic recovery timer before
starting the compositor. It refuses to start if the current terminal is not
the active local TTY1 session. The duration limit is 300 seconds. When the
test finishes, its cleanup stops the test clients, removes their temporary
profiles, and activates TTY2.

Logs are written to `test-evidence/`:

- `launcher-<run-id>.log` — launcher transcript and compositor output.
- `drm-desktop-<run-id>.log` — compositor and client output.
- `preflight-browser-<run-id>.log` — DRM device preflight.

The five-minute Smithay/Slint/Chrome/VS Code run completed successfully on
2026-12-16. Its launcher and compositor records are in
`test-evidence/launcher-20261216-084428-56413.log` and
`test-evidence/drm-desktop-20261216-084428-56413.log`.

## Isolated Ubuntu live-installer ISO

`tools/build-flowork-live-iso.sh` builds a disposable Ubuntu 24.04 Noble
root filesystem into a hybrid BIOS/UEFI live installer ISO. Unlike the legacy
`/opt/floworkos/iso-builder/build-live-iso.sh`, it never snapshots `/` or
copies host user state. It stages the runtime with
`sources/flowork-runtime/tools/stage-iso-root.sh` and validates its required
services, payload, and required application launchers before mastering the image.

The ISO boots into a live Flowork Spatial preview. A floating **Install FloworkOS**
button appears at the lower right only when booted from the live media; it opens
the Calamares installer. The installer lets the user choose a language,
keyboard, timezone, target disk/layout, and password. The login name and
installed hostname are fixed to `mrflow`. Autologin is limited to the live
preview; the installed system requires the account password at TTY3. Connector
and 9Router start automatically at boot through the lingering `mrflow` user
service manager. The ISO includes 9Router, Visual Studio Code, MrFlow, MrFlow
CLI, and Google Chrome, plus the Connector desktop entry. The live initramfs
loads `virtio_gpu` so QEMU can provide the DRM device required by the desktop.

The build host needs `debootstrap`, `squashfs-tools`, and `xorriso`, plus
official Ubuntu archive signing keys. Building the DRM compositor also needs
Rust/Cargo, `pkg-config`, and the Wayland/DRM development libraries. The VS
Code and Chrome `.deb` packages must come from their signed official
repositories and be placed in
`~/Downloads/flowork-iso-build/work/apps/`. Prepare and verify the Noble base
rootfs, then run the builder:

```sh
pkexec /usr/bin/apt-get install -y debootstrap squashfs-tools xorriso \
  libseat-dev libinput-dev libudev-dev libgbm-dev libegl-dev \
  libxkbcommon-dev libwayland-dev pkg-config
BUILD_DIR="$HOME/Downloads/flowork-iso-build"
mkdir -p "$BUILD_DIR/work/apps" "$BUILD_DIR/work/keyring"
(cd "$BUILD_DIR/work/apps" && apt-get download code google-chrome-stable)
(cd "$BUILD_DIR/work/keyring" && apt-get download ubuntu-keyring)
dpkg-deb -x "$BUILD_DIR"/work/keyring/ubuntu-keyring_*_all.deb "$BUILD_DIR/work/keyring"
pkexec debootstrap --arch=amd64 --variant=minbase \
  --keyring="$BUILD_DIR/work/keyring/usr/share/keyrings/ubuntu-archive-keyring.gpg" \
  noble "$BUILD_DIR/work/rootfs-noble" https://archive.ubuntu.com/ubuntu

bash tools/build-flowork-live-iso.sh check \
  "$BUILD_DIR/work/rootfs-noble" "$BUILD_DIR"
pkexec bash tools/build-flowork-live-iso.sh build \
  "$BUILD_DIR/work/rootfs-noble" "$BUILD_DIR"
```

`pkexec` opens the operating system's authentication dialog; never send an
administrator password through chat. The resulting
`FloworkOS-24.04-x86_64-Flowork-Installer.iso` and SHA-256 file are written to
`~/Downloads/flowork-iso-build/`. The builder refuses to overwrite an existing
ISO or staging root.

### Debian 13 trixie live-installer ISO

For a Debian 13 target, use the separate `tools/build-flowork-debian-live-iso.sh`
builder instead of the Ubuntu Noble builder. It uses the Debian trixie archive
and Debian-specific Calamares/live packages:

```sh
BUILD_DIR="$HOME/Downloads/flowork-debian-iso-build"
mkdir -p "$BUILD_DIR/work/apps" "$BUILD_DIR/work/keyring"
(cd "$BUILD_DIR/work/apps" && apt-get download code google-chrome-stable)
pkexec debootstrap --arch=amd64 --variant=minbase \
    trixie "$BUILD_DIR/work/rootfs-trixie" https://deb.debian.org/debian

bash tools/build-flowork-debian-live-iso.sh check \
    "$BUILD_DIR/work/rootfs-trixie" "$BUILD_DIR"
pkexec bash tools/build-flowork-debian-live-iso.sh build \
    "$BUILD_DIR/work/rootfs-trixie" "$BUILD_DIR"
```

The resulting ISO is `FloworkOS-Debian13-x86_64-Flowork-Installer.iso`.

### Rust-for-Linux kernel build

The kernel source is `sources/linux-rust-for-linux` at Linux `7.4.0-rc5`
(Rust-for-Linux `rust-next` snapshot). This is a pre-release kernel, not a
production/stable kernel. The verified build uses the Ubuntu 6.8 x86_64 config
as a hardware-support baseline, enables `CONFIG_RUST`, and disables
`CONFIG_MODVERSIONS` because this tree requires DWARF-based symbol versioning
when Rust and module versioning are enabled.

Install the Rust standard-library sources and check the toolchain:

```sh
rustup component add rust-src
make -C sources/linux-rust-for-linux LLVM=1 rustavailable
```

Configure and build outside the source tree:

```sh
KERNEL_SRC="$PWD/sources/linux-rust-for-linux"
BUILD_DIR="$HOME/Downloads/flowork-rust-kernel-build"
BASE_CONFIG="$HOME/Downloads/flowork-iso-build/work/rootfs-noble/boot/config-6.8.0-155-generic"
mkdir -p "$BUILD_DIR"
cp "$BASE_CONFIG" "$BUILD_DIR/.config"
"$KERNEL_SRC/scripts/config" --file "$BUILD_DIR/.config" \
  --enable RUST --disable MODVERSIONS \
  --set-str LOCALVERSION "-flowork-rust" --disable LOCALVERSION_AUTO \
  --set-str SYSTEM_TRUSTED_KEYS "" --set-str SYSTEM_REVOCATION_KEYS ""
make -C "$KERNEL_SRC" O="$BUILD_DIR" LLVM=1 olddefconfig
make -C "$KERNEL_SRC" O="$BUILD_DIR" LLVM=1 -j"$(nproc)"
make -C "$KERNEL_SRC" O="$BUILD_DIR" LLVM=1 \
  INSTALL_MOD_PATH="$BUILD_DIR" INSTALL_MOD_STRIP=1 modules_install
```

Build the DRM compositor first; the packager installs this source-built binary
instead of the prebuilt compositor in the runtime payload:

```sh
CARGO_TARGET_DIR=build/flowork-compositor-drm cargo build --release \
  --manifest-path sources/flowork-compositor/Cargo.toml --no-default-features \
  --features drm --bin flowork-compositor
cargo build --release --manifest-path sources/flowork-slint-preview/Cargo.toml \
  --bin flowork-slint-preview
```

Then, to package the kernel without replacing the existing Ubuntu-kernel ISO,
the packager copies the live rootfs and boot skeleton into a new output
directory, installs the matching modules/initramfs and source-built compositor
and Slint desktop shell, and builds a separate hybrid ISO:

```sh
pkexec bash tools/package-flowork-rust-kernel-iso.sh \
  "$HOME/Downloads/flowork-iso-build/work/rootfs-noble" \
  "$HOME/Downloads/flowork-iso-build/work/iso-root" \
  "$HOME/Downloads/flowork-rust-kernel-build" \
  "$HOME/Downloads/flowork-rust-iso-build-verified"
```

The kernel and matching initramfs booted in QEMU with the ISO attached as live
media, reached the `floworkos` serial login prompt, and initialized the
`virtio_gpu` DRM framebuffer. This direct-kernel test bypasses the ISO boot
menus; BIOS/UEFI menu boot, visual desktop interaction, and Calamares
install-and-reboot are still unverified, so this is not a production release.
The existing Ubuntu-kernel ISO remains the rollback image. The legacy
host-snapshot builder remains available only for its configured Flowork host
and should not be run on a development host to create an ISO.

The Slint launcher gives nested clients only the private Wayland display,
removes `DISPLAY`, and does not provide an X11 fallback. The desktop theme
comes from the compiled Flowork-Spatial palette and artwork. Chrome profiles
and host credentials are not copied into the ISO.

`/home/mrflow/Downloads/burn-and-release-flowork-iso.sh` is a destructive
USB-flashing and release wrapper, not a documentation editor. It targets
`/dev/sda`; do not run it just to build or test an ISO unless that is the
intended USB device and release operation.

The runtime payload can also be staged and checked independently:

```sh
sources/flowork-runtime/tools/stage-iso-root.sh /path/to/iso-root
sources/flowork-runtime/tools/validate-iso-root.sh /path/to/iso-root
```

## Current build boundaries

The MrFlow engine and daemons in the runtime payload are prebuilt x86_64
binaries. The Rust source for the canonical MrFlow engine is not present in the
Flowork OS source tree. The live-installer ISO does not by itself
establish that the Rust-for-Linux kernel boots the desktop or that installation
and hardware controls have passed QEMU or hardware testing.
