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
- `test-drm-tty1.py` — bounded live DRM test for TTY1.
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
existing TTY7 desktop. Run it from a **local interactive login on TTY1**, as
the normal user `mrflow`; do not run it from TTY7, SSH, a VS Code terminal, or
with `sudo`.

From the TTY1 login prompt, run the five-minute test:

```sh
python3 /home/mrflow/flowork-rust-workspace/test-drm-tty1.py \
  --confirm --duration-seconds 300 --url about:blank
```

The script performs a non-modesetting DRM preflight, checks that TTY7 is
available as the fallback, and arms an automatic recovery timer before
starting the compositor. It refuses to start if the current terminal is not
the active local TTY1 session. The duration limit is 300 seconds. When the
test finishes, its cleanup stops the test clients, removes their temporary
profiles, and activates TTY7.

Logs are written to `test-evidence/`:

- `launcher-<run-id>.log` — launcher transcript and compositor output.
- `drm-desktop-<run-id>.log` — compositor and client output.
- `preflight-browser-<run-id>.log` — DRM device preflight.

The five-minute Smithay/Slint/Chrome/VS Code run completed successfully on
2026-12-16. Its launcher and compositor records are in
`test-evidence/launcher-20261216-084428-56413.log` and
`test-evidence/drm-desktop-20261216-084428-56413.log`.

## ISO builder

The ISO build entrypoint used by the Downloads release/USB wrapper is
`/opt/floworkos/iso-builder/build-live-iso.sh`. The workspace documentation is
inserted into each ISO filesystem at:

- `/opt/floworkos/workspace/README.md`
- `/opt/floworkos/workspace/ARCHITECT.md`

The builder checks the generated SquashFS to verify both files match their
sources. It stages only the seven approved application launchers in the live
user profile and application menu: Chrome, Visual Studio Code, MrFlow, MrFlow
CLI, Connector, 9Router, and Alacritty. The Slint desktop exposes exactly eight
workflow actions: Vocal, Stem Split, Suno 5s, Title Gen, BG Remove, YT Cover,
4K Render, and Track Split.

The ISO Smithay desktop defaults to **TTY3 only**; it has no Smithay TTY1 boot
entry. The builder still snapshots the host root filesystem, however, so the
seven-launcher allowlist does not remove unrelated installed packages or
binaries. It removes Cargo target/build products while retaining the running
compositor and Slint executables; it also excludes development toolchains,
documentation, stale kernel/module copies, Wine (available through on-demand
hydration), WhiteSur assets, and selected non-goal applications and runtimes.
The desktop's voice/vision environments and models remain included for the
eight workflow actions. The 2026-12-17 BIOS/UEFI image measured
3,509,452,800 bytes (3.27 GiB), so the 3 GB target is **not met**. The builder
still snapshots a host root filesystem rather than installing a curated
package manifest; reaching 3 GB safely requires a dedicated minimal rootfs.
Host workspace contents, Chrome profiles, and common credential directories
are excluded.
The desktop theme comes from the Slint Flowork-Spatial palette and artwork
compiled with the TTY3 shell. Legacy GTK/XFCE/Plank/Nemo theme settings and
host `.themes` directories are no longer synchronized; legacy Flowork GTK
themes and WhiteSur theme assets are excluded from the image.
The header's **Themes** button opens the user's `~/Themes` folder in the native
Slint file browser, creating it on first use as a place for future theme
installer files.
Pre-build cache cleanup is opt-in via `FLOWORK_ISO_RUN_PREBUILD_CLEAN=1`.
A builder package also carries the documentation files as fallback inputs when
the original workspace path is unavailable.
The Slint launcher gives nested clients only the private Wayland display,
removes `DISPLAY`, and does not provide an X11 fallback.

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

The MrFlow engine, daemons, compositor, and Slint executable in the runtime
payload are prebuilt x86_64 binaries. The Rust source for the canonical MrFlow
engine is not present in the Flowork OS source tree. This workspace has not
yet completed a full reproducible ISO build.
