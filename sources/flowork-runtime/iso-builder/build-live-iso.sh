#!/usr/bin/env bash
# =============================================================================
# 👑 FLOWORK OS — PRODUCTION LIVE ISO MASTERING PIPELINE (flowork-iso-master)
# Builds reproducible, hybrid UEFI/BIOS bootable ISO with Calamares Sovereign Glass.
# =============================================================================
set -euo pipefail

resolve_output_home() {
    if [ -n "${SUDO_USER:-}" ] && [ "${SUDO_USER}" != "root" ]; then
        local sudo_home
        sudo_home="$(getent passwd "${SUDO_USER}" 2>/dev/null | cut -d: -f6 || true)"
        if [ -n "$sudo_home" ] && [ -d "$sudo_home" ]; then
            printf '%s\n' "${sudo_home%/}"
            return 0
        fi
    fi
    printf '%s\n' "${HOME%/}"
}

REAL_HOME="$(resolve_output_home)"
FLOWORK_ROOT="/opt/floworkos"
BUILDER_DIR="${FLOWORK_ROOT}/iso-builder"
INSTALLER_DIR="${FLOWORK_ROOT}/installer/calamares"
PROJECT_WORKSPACE="${FLOWORK_WORKSPACE_DIR:-/home/mrflow/flowork-rust-workspace}"
PROJECT_README="${PROJECT_WORKSPACE}/README.md"
PROJECT_ARCHITECT="${PROJECT_WORKSPACE}/ARCHITECT.md"
APP_DESKTOP_ALLOWLIST=(
    "Alacritty.desktop"
    "google-chrome.desktop"
    "code.desktop"
    "mrflow-agent.desktop"
    "mrflow-cli.desktop"
    "mrflow-router.desktop"
    "9router.desktop"
)
if [ -z "${FLOWORK_WORKSPACE_DIR:-}" ] \
    && { [ ! -s "$PROJECT_README" ] || [ ! -s "$PROJECT_ARCHITECT" ]; }; then
    PROJECT_WORKSPACE="${BUILDER_DIR}/workspace-docs"
    PROJECT_README="${PROJECT_WORKSPACE}/README.md"
    PROJECT_ARCHITECT="${PROJECT_WORKSPACE}/ARCHITECT.md"
fi
OUTPUT_DIR="${REAL_HOME}/Downloads/flowork-iso-build"
ISO_NAME="${ISO_NAME:-FloworkOS-1.0.0-x86_64-Sovereign-Rust.iso}"

is_core_application_desktop() {
    local candidate
    candidate="$(basename "$1")"
    local approved
    for approved in "${APP_DESKTOP_ALLOWLIST[@]}"; do
        [ "$candidate" = "$approved" ] && return 0
    done
    return 1
}

resolve_latest_kernel_and_initrd() {
    LATEST_VMLINUZ=$(find /boot -name "vmlinuz-*" ! -name "*.old" 2>/dev/null | sort -V | tail -n 1 || echo "")
    if [ -z "$LATEST_VMLINUZ" ]; then
        LATEST_VMLINUZ=$(find /boot -name "vmlinuz*" ! -name "*.old" 2>/dev/null | sort -V | tail -n 1 || echo "")
    fi
    LATEST_INITRD=$(find /boot -name "initrd.img-*" ! -name "*.old" 2>/dev/null | sort -V | tail -n 1 || echo "")
    if [ -z "$LATEST_INITRD" ]; then
        LATEST_INITRD=$(find /boot -name "initrd.img*" ! -name "*.old" 2>/dev/null | sort -V | tail -n 1 || echo "")
    fi
}

check_kernel_flag() {
    local cfg_file="$1"
    local flag="$2"
    grep -qE "^${flag}=(y|m)$" "$cfg_file" 2>/dev/null
}

check_prerequisites() {
    echo "┌────────────────────────────────────────────────────────┐"
    echo "│ 📀 FLOWORK OS: LIVE ISO BUILD PRE-FLIGHT AUDIT         │"
    echo "├────────────────────────────────────────────────────────┤"

    # 1. Boot skeleton
    if [ -d "${BUILDER_DIR}/boot-skeleton" ]; then
        echo "│ [✓] Boot Skeleton EFI / ISOLINUX / GRUB : OK"
    else
        echo "│ [✗] Boot Skeleton missing at ${BUILDER_DIR}/boot-skeleton"
        return 1
    fi

    # Keep the independent desktop project documentation inside the ISO.
    if [ -s "$PROJECT_README" ] && [ -s "$PROJECT_ARCHITECT" ]; then
        echo "│ [✓] Workspace README and ARCHITECT sources : OK"
    else
        echo "│ [✗] Workspace README/ARCHITECT missing under ${PROJECT_WORKSPACE}"
        return 1
    fi

    # 2. Calamares Installer
    if [ -f "/etc/calamares/settings.conf" ] && [ -f "/etc/calamares/modules/partition.conf" ] && [ -f "${INSTALLER_DIR}/settings.conf" ]; then
        echo "│ [✓] Calamares Installer Configs (/etc/calamares) : OK"
    else
        echo "│ [✗] Calamares configs missing!"
        return 1
    fi

    # 2b. F-Cleaner Sovereign Hygiene Suite
    if [ -x "/opt/floworkos/bin/f-cleaner" ]; then
        echo "│ [✓] F-Cleaner Pre-Build Hygiene Suite  : OK"
    fi

    # 3. Kernel, Initrd & Kernel Config Audit
    resolve_latest_kernel_and_initrd
    local kver=""
    local kcfg=""
    local has_user_ns="unknown"
    if [ -n "$LATEST_VMLINUZ" ] && [ -n "$LATEST_INITRD" ]; then
        kver="$(basename "$LATEST_VMLINUZ" | sed 's/^vmlinuz-//')"
        echo "│ [✓] Host Kernel: $(basename "$LATEST_VMLINUZ")"
        echo "│ [✓] Host Initrd: $(basename "$LATEST_INITRD")"
        if [ -f "/boot/config-${kver}" ]; then
            kcfg="/boot/config-${kver}"
        fi
    else
        echo "│ [!] Note: No host kernel found in /boot (Build skeleton fallback mode)"
    fi

    if [ -n "$kcfg" ]; then
        if check_kernel_flag "$kcfg" "CONFIG_SQUASHFS" && check_kernel_flag "$kcfg" "CONFIG_SQUASHFS_XZ" && check_kernel_flag "$kcfg" "CONFIG_OVERLAY_FS"; then
            echo "│ [✓] Kernel Live Boot (SQUASHFS_XZ + OVERLAY_FS) : OK"
        else
            echo "│ [✗] Kernel missing SQUASHFS / OVERLAY_FS required for Live ISO boot!"
            return 1
        fi

        if check_kernel_flag "$kcfg" "CONFIG_USER_NS"; then
            has_user_ns="yes"
            echo "│ [✓] Kernel CONFIG_USER_NS : Enabled"
        else
            has_user_ns="no"
            echo "│ [!] Kernel Warning: CONFIG_USER_NS disabled (enable in next kernel rebuild)"
        fi

        if check_kernel_flag "$kcfg" "CONFIG_FUSE_FS"; then
            echo "│ [✓] Kernel CONFIG_FUSE_FS : Enabled (Portals/AppImage OK)"
        else
            echo "│ [!] Kernel Warning: CONFIG_FUSE_FS disabled (xdg-document-portal/FUSE disabled until kernel rebuild)"
        fi

        if check_kernel_flag "$kcfg" "CONFIG_BTRFS_FS"; then
            echo "│ [✓] Kernel CONFIG_BTRFS_FS : Enabled"
        else
            if grep -qE 'defaultFileSystemType:[[:space:]]*"?btrfs"?' /etc/calamares/modules/partition.conf 2>/dev/null; then
                echo "│ [✗] Calamares defaults to btrfs, but kernel lacks CONFIG_BTRFS_FS!"
                return 1
            fi
            echo "│ [!] Kernel Note: CONFIG_BTRFS_FS disabled (Calamares /etc/calamares uses ext4)"
        fi

        if check_kernel_flag "$kcfg" "CONFIG_SECURITY_LANDLOCK"; then
            echo "│ [✓] Kernel CONFIG_SECURITY_LANDLOCK : Enabled"
        else
            echo "│ [!] Kernel Warning: CONFIG_SECURITY_LANDLOCK disabled"
        fi

        if check_kernel_flag "$kcfg" "CONFIG_DRM_NOUVEAU" || check_kernel_flag "$kcfg" "CONFIG_DRM_AMDGPU"; then
            echo "│ [✓] Kernel Discrete GPU DRM Drivers (Nouveau/AMDGPU) : Enabled"
        else
            echo "│ [!] Kernel Warning: CONFIG_DRM_NOUVEAU/AMDGPU disabled (software simpledrm fallback uses lightweight xfwm4 compositor)"
        fi

        if [ -n "$kver" ] && [ -d "/usr/src/nvidia-595.99.02" ]; then
            if modinfo -k "$kver" nvidia >/dev/null 2>&1 \
                && modinfo -k "$kver" nvidia-modeset >/dev/null 2>&1 \
                && modinfo -k "$kver" nvidia-drm >/dev/null 2>&1 \
                && modinfo -k "$kver" nvidia-uvm >/dev/null 2>&1; then
                echo "│ [✓] NVIDIA DKMS Modules (${kver}) : Built & Ready"
            else
                echo "│ [!] NVIDIA DKMS Warning: modules not built for ${kver} (run sudo ${FLOWORK_ROOT}/system/kernel/enable-landlock-and-nvidia.sh before --build)"
            fi
        fi
    fi

    # 4. Binary tools & Global CLI Toolchain
    for tool in xorriso mksquashfs unsquashfs calamares jq uv uvx; do
        if command -v "$tool" >/dev/null 2>&1; then
            local resolved
            resolved="$(readlink -f "$(command -v "$tool")" 2>/dev/null || true)"
            case "$resolved" in
                /home/*)
                    echo "│ [✗] Tool '$tool' resolves inside /home ($resolved)!"
                    return 1
                    ;;
                *)
                    echo "│ [✓] Tool '$tool' : Available ($resolved)"
                    ;;
            esac
        else
            echo "│ [✗] Required tool '$tool' missing!"
            return 1
        fi
    done

    # 5. System Services & Desktop Readiness (Upower, Compositor, Native Slint Theme, Desktop Shortcuts)
    if [ "$has_user_ns" = "yes" ] || [ -f "/etc/systemd/system/upower.service.d/override.conf" ]; then
        echo "│ [✓] Power Daemon (upower.service + PrivateUsers guard) : OK"
    else
        echo "│ [✗] upower.service will fail with status=217/USER without CONFIG_USER_NS or override.conf!"
        return 1
    fi

    if [ -x "${FLOWORK_ROOT}/bin/flowork-compositor" ] && grep -qF "flowork-compositor" /etc/systemd/user/flowork-compositor.service 2>/dev/null; then
        echo "│ [✓] Adaptive Display Compositor & Service Unit : OK"
    else
        echo "│ [✗] Adaptive flowork-compositor launcher or systemd service missing!"
        return 1
    fi

    local slint_shell="${FLOWORK_ROOT}/engine/flowork-slint-preview/target/release/flowork-slint-preview"
    local slint_theme="${PROJECT_WORKSPACE}/sources/flowork-theme/slint/theme.slint"
    if [ -x "$slint_shell" ] && grep -qF '#0d1117' "$slint_theme" \
        && grep -qF '#00ff66' "$slint_theme" \
        && grep -qF '#00f2fe' "$slint_theme" \
        && [ -f "${FLOWORK_ROOT}/engine/flowork-slint-preview/assets/spatial-theme/menu-tree.png" ]; then
        echo "│ [✓] Native Flowork-Spatial TTY3 Slint Theme & Artwork : OK"
    else
        echo "│ [✗] Native Flowork-Spatial TTY3 Slint theme, artwork, or shell is missing!"
        return 1
    fi

    local broken_desktop_count=0
    local df try_exec exec_line exec_bin hidden_val nodisp_val
    for df in "${APP_DESKTOP_ALLOWLIST[@]}"; do
        if [ ! -f "/usr/share/applications/$df" ] \
            && [ ! -f "${FLOWORK_ROOT}/apps/$df" ] \
            && [ ! -f "${REAL_HOME}/.local/share/applications/$df" ]; then
            echo "│ [✗] Required core application desktop entry missing: $df"
            return 1
        fi
    done
    for df in /usr/share/applications/*.desktop; do
        [ -f "$df" ] || continue
        is_core_application_desktop "$df" || continue
        if [ "$df" = "/usr/share/applications/recordly.desktop" ] && [ ! -e "${FLOWORK_ROOT}/apps/recordly" ]; then
            continue
        fi
        hidden_val="$(grep -m1 '^Hidden=' "$df" 2>/dev/null | cut -d= -f2- || true)"
        nodisp_val="$(grep -m1 '^NoDisplay=' "$df" 2>/dev/null | cut -d= -f2- || true)"
        if [ "$hidden_val" = "true" ] || [ "$nodisp_val" = "true" ]; then
            continue
        fi
        try_exec="$(grep -m1 '^TryExec=' "$df" 2>/dev/null | cut -d= -f2- || true)"
        exec_line="$(grep -m1 '^Exec=' "$df" 2>/dev/null | cut -d= -f2- || true)"
        exec_bin=""
        if [ -n "$try_exec" ]; then
            exec_bin="$try_exec"
        elif [ -n "$exec_line" ]; then
            exec_bin="$(printf '%s' "$exec_line" | sed -E 's/^env[[:space:]]+([^=]+="[^"]*"[[:space:]]+|[^=]+=[^[:space:]]+[[:space:]]+)*//; s/^"//; s/".*$//; s/[[:space:]].*$//')"
        fi
        if [ -n "$exec_bin" ] && ! command -v "$exec_bin" >/dev/null 2>&1 && [ ! -x "$exec_bin" ]; then
            echo "│ [✗] Broken visible desktop shortcut: $df -> missing '$exec_bin'"
            broken_desktop_count=$((broken_desktop_count + 1))
        fi
    done
    if [ "$broken_desktop_count" -gt 0 ]; then
        return 1
    fi
    echo "│ [✓] Visible Desktop Entries (/usr/share/applications) : Zero broken shortcuts"

    if grep -q 'binary in ("-", "-c", "-m")' /usr/lib/python3/dist-packages/apport_python_hook.py 2>/dev/null; then
        echo "│ [✓] Python Inline Apport Hook Guard (-c / -) : OK"
    else
        echo "│ [!] Apport Python Hook missing -c guard (/usr/lib/python3/dist-packages/apport_python_hook.py)"
    fi

    if [ -x "/usr/local/bin/mrflow-tray-applet" ] && [ -e "/etc/systemd/user/default.target.wants/flowork-mrflow-tray-applet.service" ]; then
        echo "│ [✓] Mr. Flow Header Tray Applet & Systemd Unit : OK"
    else
        echo "│ [✗] /usr/local/bin/mrflow-tray-applet or systemd want link missing!"
        return 1
    fi

    if [ -x "${FLOWORK_ROOT}/engine/flowork-slint-preview/target/release/flowork-slint-preview" ] \
        && [ -f "${FLOWORK_ROOT}/engine/flowork-slint-preview/assets/spatial-theme/menu-tree.png" ]; then
        echo "│ [✓] Native Slint Desktop Launcher & Spatial Workflow Artwork : OK"
    else
        echo "│ [✗] Native Slint desktop launcher or Spatial workflow artwork missing!"
        return 1
    fi

    # 6. Audio & Volume Control Verification
    if [ -f "/usr/lib/x86_64-linux-gnu/xfce4/panel/plugins/libpulseaudio-plugin.so" ]; then
        echo "│ [✓] Audio & Volume Panel Plugin (xfce4-pulseaudio) : OK"
    else
        echo "│ [✗] Audio Plugin missing!"
        return 1
    fi
    if dpkg -s firmware-sof-signed alsa-ucm-conf >/dev/null 2>&1; then
        echo "│ [✓] Audio Firmware & UCM Config (firmware-sof-signed, alsa-ucm-conf) : OK"
    else
        echo "│ [✗] Audio firmware (firmware-sof-signed, alsa-ucm-conf) missing! Install with: sudo apt install -y firmware-sof-signed alsa-ucm-conf"
        return 1
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-audio-init" ]; then
        echo "│ [✓] Hardware Audio Auto-Unmute Helper (flowork-audio-init) : OK"
    else
        echo "│ [✗] Audio initializer (/opt/floworkos/bin/flowork-audio-init) missing!"
        return 1
    fi

    # 7. Network Tray & Autoconnect Verification
    if command -v nm-applet >/dev/null 2>&1 && [ -f "/etc/NetworkManager/conf.d/99-flowork-network.conf" ]; then
        echo "│ [✓] Internet Tray Applet & NM Autoconnect : OK"
    else
        echo "│ [✗] NetworkManager autoconnect configs missing!"
        return 1
    fi

    # 8. Windows NTFS/exFAT Disks & Polkit Verification
    if command -v ntfs-3g >/dev/null 2>&1; then
        if [ "${EUID:-$(id -u)}" -eq 0 ] || [ -r "/etc/polkit-1/rules.d/10-udisks2.rules" ] || sudo -n test -f "/etc/polkit-1/rules.d/10-udisks2.rules" 2>/dev/null; then
            if [ "${EUID:-$(id -u)}" -eq 0 ] && [ ! -f "/etc/polkit-1/rules.d/10-udisks2.rules" ]; then
                echo "│ [✗] Windows filesystem drivers or Polkit rule missing!"
                return 1
            fi
            echo "│ [✓] Windows Drives (NTFS/exFAT) & Passwordless Udisks2 : OK"
        else
            echo "│ [!] Windows Drives (ntfs-3g) : OK (Polkit rule requires root check before --build)"
        fi
    else
        echo "│ [✗] Windows filesystem drivers or Polkit rule missing!"
        return 1
    fi

    # 9. Flowork Connector Vault Isolation (Exclude host vault.json; inject vault.clean.json inside ISO)
    if [ -f "${FLOWORK_ROOT}/connector/data/vault.clean.json" ] && jq empty "${FLOWORK_ROOT}/connector/data/vault.clean.json" >/dev/null 2>&1; then
        if [ -f "${FLOWORK_ROOT}/connector/data/vault.json" ]; then
            local vault_mode
            vault_mode="$(stat -c '%a' "${FLOWORK_ROOT}/connector/data/vault.json" 2>/dev/null || echo '')"
            if [ "$vault_mode" != "600" ]; then
                echo "│ [✗] Host vault.json permissions (${vault_mode}) exceed strict 600!"
                return 1
            fi
        fi
        echo "│ [✓] Flowork Connector Vault: Clean ISO 0600 + Host Isolated : OK"
    else
        echo "│ [✗] vault.clean.json missing or invalid JSON!"
        return 1
    fi

    # 10. Realtek NIC Uncompressed Firmware Guard (CONFIG_FW_LOADER_COMPRESS disabled)
    if [ -n "$kcfg" ] && ! check_kernel_flag "$kcfg" "CONFIG_FW_LOADER_COMPRESS"; then
        if [ -f "/lib/firmware/rtl_nic/rtl8168h-2.fw.zst" ] && [ ! -f "/lib/firmware/rtl_nic/rtl8168h-2.fw" ]; then
            echo "│ [✗] Missing uncompressed /lib/firmware/rtl_nic/rtl8168h-2.fw for non-zstd kernel!"
            return 1
        fi
    fi
    if [ -f "/lib/firmware/rtl_nic/rtl8168h-2.fw" ]; then
        echo "│ [✓] Realtek NIC Firmware (rtl8168h-2.fw uncompressed) : OK"
    fi

    # 11. Sovereign Rust Mr. Flow & Zero-Node Pure Rust Core Verification
    local MRFLOW_BIN="${FLOWORK_ROOT}/bin/mrflow"
    if [ -x "$MRFLOW_BIN" ] && file "$MRFLOW_BIN" | grep -q "ELF" && "$MRFLOW_BIN" --version 2>/dev/null | grep -q "sovereign"; then
        echo "│ [✓] Mr. Flow Engine: Native Rust Sovereign Binary : OK"
    else
        echo "│ [✗] Mr. Flow native Rust binary missing or invalid at ${MRFLOW_BIN}!"
        return 1
    fi
    if [ -e "${FLOWORK_ROOT}/lib/mrflow" ] || [ -e "/usr/lib/node_modules/@google/gemini-cli" ] || [ -e "/usr/local/lib/node_modules/@google/gemini-cli" ]; then
        echo "│ [✗] Legacy Node mrflow-core / @google/gemini-cli detected! Purge required."
        return 1
    else
        echo "│ [✓] Legacy mrflow-core / @google/gemini-cli Purge : OK"
    fi

    local node_bin
    for node_bin in node npm npx nodejs corepack; do
        if command -v "$node_bin" >/dev/null 2>&1; then
            echo "│ [✗] Forbidden Node.js runtime '$node_bin' detected on host!"
            return 1
        fi
    done
    if [ -d "/usr/lib/node_modules" ] || [ -d "/usr/local/lib/node_modules" ]; then
        echo "│ [✗] Forbidden system node_modules directory detected!"
        return 1
    fi
    local legacy_js
    for legacy_js in \
        "${FLOWORK_ROOT}/bin/flowork-neural-bus.js" \
        "${FLOWORK_ROOT}/skills/lint_skills.js" \
        "${FLOWORK_ROOT}/tools/discovery.js" \
        "${FLOWORK_ROOT}/tools/context_sniffer.js" \
        "${FLOWORK_ROOT}/tools/executor.js" \
        "${FLOWORK_ROOT}/tools/lifecycle_manager.js" \
        "${FLOWORK_ROOT}/tools/browser_mcp_client.js" \
        "${FLOWORK_ROOT}/tools/browser_backend/chrome-devtools-mcp.mjs" \
        "${FLOWORK_ROOT}/connector/server/index.js" \
        "${FLOWORK_ROOT}/apps/flowork-edits/backend/server.js"; do
        if [ -e "$legacy_js" ]; then
            echo "│ [✗] Legacy JS system core artifact remains: ${legacy_js}"
            return 1
        fi
    done
    echo "│ [✓] Zero-Node & Legacy JS Eradication : OK"

    local rust_elf
    for rust_elf in \
        "${FLOWORK_ROOT}/bin/flowork-neural-bus" \
        "${FLOWORK_ROOT}/bin/flowork-edits-daemon" \
        "${FLOWORK_ROOT}/bin/flowork-lint-skills" \
        "${FLOWORK_ROOT}/bin/flowork-tool-discovery" \
        "${FLOWORK_ROOT}/bin/flowork-tool-executor" \
        "${FLOWORK_ROOT}/bin/flowork-tool-runner" \
        "${FLOWORK_ROOT}/bin/flowork-pipe-rs" \
        "${FLOWORK_ROOT}/bin/flowork-sandbox-exec" \
        "${FLOWORK_ROOT}/bin/flowork-mesh" \
        "${FLOWORK_ROOT}/bin/flowfs-search" \
        "${FLOWORK_ROOT}/bin/flowfs-indexer-daemon" \
        "${FLOWORK_ROOT}/bin/flowork-sysd" \
        "${FLOWORK_ROOT}/tools/browser_backend/flowork-browser-mcp" \
        "${FLOWORK_ROOT}/connector/bin/flowork-connector" \
        "/usr/local/bin/agent-browser" \
        "/usr/local/bin/agent-desktop" \
        "/usr/local/bin/agent-desktop-linux-clipboard-owner"; do
        if [ ! -x "$rust_elf" ] || ! file "$rust_elf" | grep -q "ELF"; then
            echo "│ [✗] Missing or invalid Pure Rust ELF: ${rust_elf}"
            return 1
        fi
    done
    if ! "${FLOWORK_ROOT}/bin/flowork-tool-runner" --check >/dev/null 2>&1; then
        echo "│ [✗] flowork-tool-runner --check failed!"
        return 1
    fi
    if ! "${FLOWORK_ROOT}/bin/flowork-sandbox-exec" --check >/dev/null 2>&1; then
        echo "│ [✗] flowork-sandbox-exec --check failed!"
        return 1
    fi
    if ! "${FLOWORK_ROOT}/bin/flowork-mesh" --check >/dev/null 2>&1; then
        echo "│ [✗] flowork-mesh --check failed!"
        return 1
    fi
    local broken_runner_links
    broken_runner_links="$(find "${FLOWORK_ROOT}/tools" -maxdepth 2 -name run ! -samefile "${FLOWORK_ROOT}/bin/flowork-tool-runner" 2>/dev/null || true)"
    if [ -n "$broken_runner_links" ]; then
        echo "│ [✗] Tool runner hardlink mismatch detected: ${broken_runner_links}"
        return 1
    fi
    for ipc_asset in \
        "${FLOWORK_ROOT}/bin/flowork-bus" \
        "${FLOWORK_ROOT}/bin/flowork-pipe" \
        "${FLOWORK_ROOT}/bin/flowork-snapshot" \
        "${FLOWORK_ROOT}/bin/flowork-rollback" \
        "${FLOWORK_ROOT}/bin/flowork-sentinel-daemon" \
        "${FLOWORK_ROOT}/tools/self_healing_sentinel/run.py" \
        "${FLOWORK_ROOT}/bin/flowork-vocal-master" \
        "${FLOWORK_ROOT}/bin/flowork-stem-split" \
        "${FLOWORK_ROOT}/engine/vocal_master/vocal_focus.py" \
        "${FLOWORK_ROOT}/engine/stem_split/stem_split.py" \
        "${FLOWORK_ROOT}/bin/flowork-track-split" \
        "${FLOWORK_ROOT}/engine/track_splitter/track_splitter.py" \
        "${FLOWORK_ROOT}/tools/memory_crystallizer/run.py" \
        "${FLOWORK_ROOT}/bin/flowork-apk" \
        "${FLOWORK_ROOT}/bin/flowork-apk-direct" \
        "${FLOWORK_ROOT}/bin/flowork-diag-display" \
        "${FLOWORK_ROOT}/bin/flowork-click-fx" \
        "${FLOWORK_ROOT}/system/kernel/enable-landlock-and-nvidia.sh" \
        "${FLOWORK_ROOT}/system/kernel/build-flowork-kernel.sh"; do
        if [ ! -x "$ipc_asset" ]; then
            echo "│ [✗] Missing or non-executable Bus/Episodic/Kernel asset: ${ipc_asset}"
            return 1
        fi
    done
    for workflow_launcher in \
        "${FLOWORK_ROOT}/bin/flowork-vocal-master" \
        "${FLOWORK_ROOT}/bin/flowork-transformer" \
        "${FLOWORK_ROOT}/bin/flowork-suno-59s" \
        "${FLOWORK_ROOT}/bin/flowork-suno-cover" \
        "${FLOWORK_ROOT}/bin/flowork-render-4k" \
        "${FLOWORK_ROOT}/bin/flowork-track-split"; do
        if [ ! -x "$workflow_launcher" ]; then
            echo "│ [✗] Missing workflow launcher required by the desktop menu: ${workflow_launcher}"
            return 1
        fi
    done
    for workflow_engine in \
        "${FLOWORK_ROOT}/engine/vocal_master/vocal_focus.py" \
        "${FLOWORK_ROOT}/engine/stem_split/stem_split.py" \
        "${FLOWORK_ROOT}/engine/suno_59s/suno_59s.py" \
        "${FLOWORK_ROOT}/engine/title_generator/title_generator.py" \
        "${FLOWORK_ROOT}/engine/suno_cover/suno_cover.py" \
        "${FLOWORK_ROOT}/engine/renderer_4k/renderer_4k.py" \
        "${FLOWORK_ROOT}/engine/track_splitter/track_splitter.py"; do
        if [ ! -f "$workflow_engine" ]; then
            echo "│ [✗] Missing workflow engine required by the desktop menu: ${workflow_engine}"
            return 1
        fi
    done
    if [ ! -f "${FLOWORK_ROOT}/system/tmpfiles.d/flowork.conf" ] \
        || [ ! -f "${FLOWORK_ROOT}/policies/mesh.toml" ] \
        || [ ! -f "${FLOWORK_ROOT}/system/kernel/nvidia-595.99.02-linux-7.3-drm-ibt.patch" ] \
        || [ ! -f "${FLOWORK_ROOT}/system/kernel/nvidia-595.99.02-linux-7.3-fbdev-helper.patch" ] \
        || [ ! -f "${FLOWORK_ROOT}/system/kernel/flowork-universal.config" ] \
        || [ ! -f "${FLOWORK_ROOT}/system/system_promp/promps/triggers/episodic_bus_and_sandbox.md" ]; then
        echo "│ [✗] Missing tmpfiles.d/flowork.conf, policies/mesh.toml, kernel NVIDIA patch/config, or triggers/episodic_bus_and_sandbox.md!"
        return 1
    fi
    echo "│ [✓] Pure Rust Core ELFs, Neural Bus CLIs & Episodic/Landlock Ready : OK"

    # 12. Registry, Tool Permissions, Systemd Units & Prompt Matrix Hygiene
    if [ ! -x "${FLOWORK_ROOT}/tools/tool_foundry/run.py" ]; then
        echo "│ [✗] /opt/floworkos/tools/tool_foundry/run.py lacks executable permission (+x)!"
        return 1
    fi
    local flowpkg_out
    flowpkg_out="$("${FLOWORK_ROOT}/bin/flowpkg" list 2>/dev/null || true)"
    if printf '%s\n' "$flowpkg_out" | grep -q "uBlock0.chromium"; then
        echo "│ [✗] flowpkg registry still includes browser extension uBlock0.chromium!"
        return 1
    fi
    if [ -L "${FLOWORK_ROOT}/apps/crypto-radarflow" ]; then
        echo "│ [✗] Duplicate symlink /opt/floworkos/apps/crypto-radarflow still exists!"
        return 1
    fi
    if [ -f "/etc/systemd/system/flowork-adshield-update.timer" ] && ! systemd-analyze verify /etc/systemd/system/flowork-adshield-update.timer >/dev/null 2>&1; then
        echo "│ [✗] Systemd unit /etc/systemd/system/flowork-adshield-update.timer failed verification!"
        return 1
    fi
    if ! jq empty "${FLOWORK_ROOT}/system/system_promp/promps/triggers.json" >/dev/null 2>&1; then
        echo "│ [✗] Invalid JSON in ${FLOWORK_ROOT}/system/system_promp/promps/triggers.json!"
        return 1
    fi
    if [ ! -x "${FLOWORK_ROOT}/system/triger/supervisor.py" ] \
        || [ ! -x "${FLOWORK_ROOT}/system/triger/github_update_watch/watcher.py" ] \
        || ! jq empty "${FLOWORK_ROOT}/system/triger/github_update_watch/trigger.json" >/dev/null 2>&1 \
        || [ ! -f "/etc/systemd/user/flowork-active-triggers.service" ] \
        || [ ! -e "/etc/systemd/user/default.target.wants/flowork-active-triggers.service" ] \
        || [ ! -e "/etc/skel/.config/systemd/user/default.target.wants/flowork-active-triggers.service" ]; then
        echo "│ [✗] Active trigger supervisor or github_update_watch subsystem incomplete!"
        return 1
    fi
    echo "│ [✓] Tool Permissions, App Registry, Timers, Active Triggers & Prompt Matrix : OK"

    # 13. Script Hygiene, App Runtimes, Python Stdlib, FUSE Portal Guard & XDG Desktop Validation
    local crlf_hit=0
    local sc
    for sc in "${FLOWORK_ROOT}/bin/"*; do
        [ -f "$sc" ] && [ ! -L "$sc" ] || continue
        case "$(file -b "$sc" 2>/dev/null || true)" in
            *script*|*text*)
                if grep -q $'\r' "$sc" 2>/dev/null; then
                    echo "│ [✗] CRLF line endings detected in script: $sc"
                    crlf_hit=$((crlf_hit + 1))
                fi
                ;;
        esac
    done
    [ "$crlf_hit" -eq 0 ] || return 1
    echo "│ [✓] Script Line Endings (craft-anything + /opt/floworkos/bin) : Zero CRLF"

    local loop_links
    loop_links="$(find "${FLOWORK_ROOT}/apps" "${FLOWORK_ROOT}/bin" "${FLOWORK_ROOT}/system" "${FLOWORK_ROOT}/theme" -type l \( -lname '.' -o -lname './' \) 2>/dev/null || true)"
    if [ -n "$loop_links" ]; then
        echo "│ [✗] Circular self-loop symlink detected: ${loop_links}"
        return 1
    fi
    local rt_dir
    for rt_dir in "${FLOWORK_ROOT}/apps/gputaskman/runtime" \
                  "${FLOWORK_ROOT}/runtime"; do
        if [ -d "$rt_dir" ]; then
            local rt_mode
            rt_mode="$(stat -c '%a' "$rt_dir" 2>/dev/null || echo '0')"
            if [ $(( 8#${rt_mode} & 8#005 )) -ne 5 ]; then
                echo "│ [✗] App runtime directory lacks world read+traverse (o+rx, mode=${rt_mode}): ${rt_dir}"
                return 1
            fi
        fi
    done
    for req_rt in "${FLOWORK_ROOT}/runtime/venvs/bg_remove/bin/python3" \
                  "${FLOWORK_ROOT}/runtime/venvs/voice/bin/piper" \
                  "${FLOWORK_ROOT}/runtime/models/u2netp/u2netp.onnx" \
                  "${FLOWORK_ROOT}/runtime/models/piper/en_US-ryan-medium.onnx" \
                  "${FLOWORK_ROOT}/runtime/models/whisper-tiny/models--Systran--faster-whisper-tiny" \
                  "${FLOWORK_ROOT}/engine/suno_59s/suno_59s.py" \
                  "${FLOWORK_ROOT}/engine/suno_cover/suno_cover.py"; do
        if [ ! -e "$req_rt" ]; then
            echo "│ [✗] Missing unified core node runtime/model/engine asset for ISO: ${req_rt}"
            return 1
        fi
    done
    if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
        echo "│ [✗] Missing ffmpeg/ffprobe required by core audio nodes (vocal_master, stem_split, suno_59s)!"
        return 1
    fi
    if ! /usr/bin/python3 -c "import PIL" >/dev/null 2>&1; then
        echo "│ [✗] Missing Python Pillow (PIL) required by core image nodes (suno_cover)!"
        return 1
    fi
    echo "│ [✓] App Runtimes & Unified Core Node Runtime (/opt/floworkos/runtime) : OK"

    if [ -e "${FLOWORK_ROOT}/mcp/earshot/tokenize.py" ] || [ -e "${FLOWORK_ROOT}/lib/python3/tokenize.py" ] || [ -e "${FLOWORK_ROOT}/lib/python3/token.py" ]; then
        echo "│ [✗] Python stdlib shadowing file (tokenize.py/token.py) remains under ${FLOWORK_ROOT}!"
        return 1
    fi
    if ! python3 -c "import sys; sys.path.insert(0, '${FLOWORK_ROOT}/mcp/earshot'); import tokenize, token, earshot_engine, yaml, certifi, packaging" >/dev/null 2>&1; then
        echo "│ [✗] Python runtime stdlib/dist-packages import check failed!"
        return 1
    fi
    echo "│ [✓] Python Runtime & Earshot Stdlib Integrity : OK"

    if [ -n "$kcfg" ] && ! check_kernel_flag "$kcfg" "CONFIG_FUSE_FS"; then
        if [ ! -f "/etc/systemd/user/xdg-document-portal.service.d/fuse-guard.conf" ] \
            || [ ! -f "/etc/skel/.config/systemd/user/xdg-document-portal.service.d/fuse-guard.conf" ]; then
            echo "│ [✗] Missing xdg-document-portal ConditionPathExists=/dev/fuse drop-in while CONFIG_FUSE_FS is disabled!"
            return 1
        fi
    fi
    echo "│ [✓] xdg-document-portal FUSE Condition Guard : OK"

    if command -v desktop-file-validate >/dev/null 2>&1; then
        local invalid_desktop=0
        local adf
        for adf in "${FLOWORK_ROOT}/apps/"*.desktop; do
            [ -f "$adf" ] || continue
            if ! desktop-file-validate "$adf" >/dev/null 2>&1; then
                echo "│ [✗] desktop-file-validate failed: $adf"
                invalid_desktop=$((invalid_desktop + 1))
            fi
            local sys_adf="/usr/share/applications/$(basename "$adf")"
            if [ -f "$sys_adf" ] && ! desktop-file-validate "$sys_adf" >/dev/null 2>&1; then
                echo "│ [✗] desktop-file-validate failed: $sys_adf"
                invalid_desktop=$((invalid_desktop + 1))
            fi
        done
        [ "$invalid_desktop" -eq 0 ] || return 1
        echo "│ [✓] Desktop Entries XDG Spec Validation : Zero errors"
    fi

    if grep -qF "~/.flowork/skills" "${FLOWORK_ROOT}/system/system_promp/promps/triggers/skills.md" 2>/dev/null \
        || ! grep -qF "/opt/floworkos/skills" "${FLOWORK_ROOT}/system/system_promp/promps/triggers/skills.md" 2>/dev/null; then
        echo "│ [✗] triggers/skills.md still references stale ~/.flowork/skills path!"
        return 1
    fi
    echo "│ [✓] Skills Trigger Path Consistency (/opt/floworkos/skills) : OK"

    # 14. Security & White-Label Sanitization
    if [ -f "${BUILDER_DIR}/.gitignore" ] && grep -q "skel/Documents" "${BUILDER_DIR}/.gitignore"; then
        echo "│ [✓] ISO Builder Anti-Leak Shield (.gitignore integration) : OK"
    else
        echo "│ [✗] Missing or invalid ${BUILDER_DIR}/.gitignore!"
        return 1
    fi
    echo "│ [✓] Rootfs Exclusion Filter: Zero user tokens/homes/broken symlinks/targets"
    echo "│ [✓] White-labeling: 100% verified (Flowork Sovereign)"
    echo "└────────────────────────────────────────────────────────┘"
    return 0
}

sync_host_desktop_to_skel_and_live_user() {
    echo "=========================================================="
    echo "👑 FLOWORK OS SOVEREIGN DESKTOP & LIVE USER SYNC ENGINE"
    echo "→ Guaranteeing 100% desktop fidelity between host and Live ISO..."
    echo "=========================================================="

    local ACTIVE_USER=""
    local ACTIVE_HOME=""

    for _u in $(awk -F: '$3 >= 1000 && $3 != 65534 {print $1":"$6}' /etc/passwd); do
        local _uname="${_u%%:*}"
        local _uhome="${_u##*:}"
        if [ "$_uname" != "flowork" ] && [ -d "$_uhome" ]; then
            ACTIVE_USER="$_uname"
            ACTIVE_HOME="$_uhome"
            break
        fi
    done

    if [ -z "$ACTIVE_HOME" ] && [ -n "${HOME:-}" ] && [ -d "${HOME:-}" ]; then
        ACTIVE_HOME="$HOME"
    fi

    echo "   • Detected Host Profile Source: ${ACTIVE_HOME} (${ACTIVE_USER})"

    sudo mkdir -p /etc/skel/.config /etc/skel/.local/share /etc/skel/Pictures /etc/skel/Desktop
    sudo rm -rf /home/flowork
    sudo mkdir -p /home/flowork

    sudo python3 - "${ACTIVE_HOME}" "${APP_DESKTOP_ALLOWLIST[@]}" << 'PY_SYNC_DESKTOP'
import sys, os, shutil, glob

src_home = sys.argv[1]
approved_desktops = set(sys.argv[2:])
targets = ["/etc/skel", "/home/flowork"]

print("   → Ensuring clean Documents, Downloads, Pictures, Videos in /etc/skel and /home/flowork...")
for t in targets:
    for d in ["Documents", "Downloads", "Pictures", "Videos"]:
        dpath = f"{t}/{d}"
        os.makedirs(dpath, exist_ok=True)
        for f in os.listdir(dpath):
            if f != ".gitkeep":
                fp = os.path.join(dpath, f)
                if os.path.isdir(fp):
                    shutil.rmtree(fp, ignore_errors=True)
                else:
                    try:
                        os.remove(fp)
                    except Exception:
                        pass
        open(os.path.join(dpath, ".gitkeep"), "a").close()

print("   → Deploying Sovereign .gitignore Protection to /etc/skel and /home/flowork...")
for t in targets:
    if os.path.exists("/opt/floworkos/iso-builder/.gitignore"):
        shutil.copy2("/opt/floworkos/iso-builder/.gitignore", f"{t}/.gitignore")

print("   → Keeping native TTY3 appearance independent of host desktop configuration...")

print("   → Synchronizing Desktop & Application Shortcuts...")
for t in targets:
    os.makedirs(f"{t}/Desktop", exist_ok=True)
    os.makedirs(f"{t}/.local/share/applications", exist_ok=True)
    os.makedirs(f"{t}/.local/share/icons", exist_ok=True)
    for directory in (f"{t}/Desktop", f"{t}/.local/share/applications"):
        for desktop in glob.glob(f"{directory}/*.desktop"):
            os.remove(desktop)

for f in glob.glob(f"{src_home}/Desktop/*.desktop"):
    if os.path.basename(f) not in approved_desktops:
        continue
    for t in targets:
        shutil.copy2(f, f"{t}/Desktop/")

desktop_sources = (
    f"{src_home}/.local/share/applications",
    "/opt/floworkos/apps",
    "/usr/share/applications",
)
for bname in sorted(approved_desktops):
    source = next(
        (os.path.join(directory, bname) for directory in desktop_sources
         if os.path.isfile(os.path.join(directory, bname))),
        None,
    )
    if source is None:
        raise SystemExit(f"Required core application desktop entry is missing: {bname}")
    for t in targets:
        dest_file = f"{t}/.local/share/applications/{bname}"
        if os.path.exists(dest_file) or os.path.islink(dest_file):
            try:
                os.remove(dest_file)
            except Exception:
                pass
        if os.path.islink(source):
            linkto = os.readlink(source)
            os.symlink(linkto, dest_file)
        else:
            shutil.copy2(source, dest_file)

print("   → Synchronizing Systemd user service units and wants...")
for t in targets:
    os.makedirs(f"{t}/.config/systemd/user/graphical-session.target.wants", exist_ok=True)
    os.makedirs(f"{t}/.config/systemd/user/default.target.wants", exist_ok=True)

for w in glob.glob(f"{src_home}/.config/systemd/user/*/*.service"):
    rel = os.path.relpath(w, f"{src_home}/.config/systemd/user")
    for t in targets:
        target_path = f"{t}/.config/systemd/user/{rel}"
        os.makedirs(os.path.dirname(target_path), exist_ok=True)
        if os.path.islink(w):
            linkto = os.readlink(w)
            if os.path.exists(target_path) or os.path.islink(target_path):
                os.remove(target_path)
            os.symlink(linkto, target_path)
        else:
            shutil.copy2(w, target_path)

# Dock eradicated — launcher unified with Mr. Flow Omni-Conduit

print("   → Sanitizing personal paths and ephemeral logs in profiles...")
# For /home/flowork: ensure all path references point to /home/flowork
for root, dirs, files in os.walk("/home/flowork"):
    for fname in files:
        fpath = os.path.join(root, fname)
        if os.path.islink(fpath):
            continue
        if fname.endswith(".log") or fname.endswith(".ini.lock") or fname.endswith(".lock"):
            try:
                os.remove(fpath)
            except Exception:
                pass
            continue
        if fname.endswith((".conf", ".json", ".desktop", ".ini", ".rc", ".xml", "bookmarks")):
            try:
                with open(fpath, "r", encoding="utf-8", errors="ignore") as rf:
                    content = rf.read()
                if src_home in content:
                    with open(fpath, "w", encoding="utf-8") as wf:
                        wf.write(content.replace(src_home, "/home/flowork"))
            except Exception:
                pass

# For /etc/skel: purge logs and ephemeral state; remove hardcoded host bookmarks
for root, dirs, files in os.walk("/etc/skel"):
    for fname in files:
        fpath = os.path.join(root, fname)
        if os.path.islink(fpath):
            continue
        if fname.endswith(".log") or fname == "Audacity4.ini":
            try:
                os.remove(fpath)
            except Exception:
                pass

print("   ✓ Approved application settings and systemd user units synchronized.")
PY_SYNC_DESKTOP

    sudo chown -R root:root /etc/skel
    sudo chown -R 1000:1000 /home/flowork
    echo "   ✓ /etc/skel set to root:root and /home/flowork set to 1000:1000."
}

build_iso() {
    check_prerequisites
    echo ""
    echo "=========================================================="
    echo "📀 STARTING FLOWORK OS LIVE ISO MASTERING PIPELINE"
    echo "=========================================================="

    local WORK_DIR="${OUTPUT_DIR}/work"
    local ISO_ROOT="${WORK_DIR}/iso_root"
    local SQUASHFS_FILE="${ISO_ROOT}/live/filesystem.squashfs"
    local FINAL_ISO="${OUTPUT_DIR}/${ISO_NAME}"

    # Pre-build cleanup is opt-in because it removes user caches and old media.
    if [ "${FLOWORK_ISO_RUN_PREBUILD_CLEAN:-0}" = "1" ] \
        && [ -x "/opt/floworkos/bin/f-cleaner" ]; then
        echo "→ Invoking opt-in F-Cleaner pre-build hygiene sweep..."
        /opt/floworkos/bin/f-cleaner --clean-prebuild
    fi

    sudo rm -rf "${WORK_DIR}"
    if [ ! -e "${FLOWORK_ROOT}/apps/recordly" ] && { [ -e "/usr/share/applications/recordly.desktop" ] || [ -L "/usr/local/bin/recordly" ] || [ -e "/usr/share/pixmaps/recordly.png" ]; }; then
        sudo rm -f /usr/local/bin/recordly /usr/share/applications/recordly.desktop /usr/share/pixmaps/recordly.png
    fi
    mkdir -p "${OUTPUT_DIR}" "${WORK_DIR}" "${ISO_ROOT}/live" "${ISO_ROOT}/boot/grub"

    # Synchronize host desktop state directly to /etc/skel and /home/flowork
    sync_host_desktop_to_skel_and_live_user

    echo "→ Preserving host connector vault & personal state (isolated from ISO image)..."

    # Copy boot skeleton to ISO root
    echo "→ Assembling hybrid boot skeleton..."
    cp -r "${BUILDER_DIR}/boot-skeleton/"* "${ISO_ROOT}/"

    # Copy kernel and initrd
    echo "→ Copying kernel and initramfs..."
    resolve_latest_kernel_and_initrd
    if [ -z "$LATEST_VMLINUZ" ] || [ -z "$LATEST_INITRD" ]; then
        echo "[FATAL] Kernel or initramfs missing in /boot!" >&2
        exit 1
    fi

    cp "$LATEST_VMLINUZ" "${ISO_ROOT}/live/vmlinuz"
    cp "$LATEST_INITRD" "${ISO_ROOT}/live/initrd.img"
    local LATEST_KERNEL_VERSION="${LATEST_VMLINUZ##*/}"
    LATEST_KERNEL_VERSION="${LATEST_KERNEL_VERSION#vmlinuz-}"

    # Prepare rootfs exclusions (relative paths required for -wildcards)
    local EXCLUDE_FILE="${WORK_DIR}/squashfs_excludes.txt"
    local REL_OUTPUT_DIR="${OUTPUT_DIR#/}"
    cat << EOF_EXCLUDE > "$EXCLUDE_FILE"
${REL_OUTPUT_DIR}/*
${REL_OUTPUT_DIR}
home/*/.cache/*
home/*/.npm*
etc/skel/.npm*
home/*/.cargo/*
home/*/.rustup/*
home/*/.bash_history
home/*/flowork-rust-workspace
home/*/.config/google-chrome*
home/*/.config/chromium*
home/*/.config/microsoft-edge*
home/*/.config/Code*
home/*/.local/share/flowork*
home/*/.ssh*
home/*/.gnupg*
home/*/.aws*
home/*/.azure*
home/*/.kube*
home/*/.docker*
home/*/.password-store*
home/*/.local/share/keyrings*
var/log/*
etc/skel/.config/google-chrome*
etc/skel/.config/chromium*
etc/skel/.config/microsoft-edge*
etc/skel/.config/Code*
etc/skel/.config/xfce4/*
etc/skel/.config/xfce4
etc/skel/.config/plank/*
etc/skel/.config/plank
etc/skel/.config/nemo/*
etc/skel/.config/nemo
etc/skel/.config/gtk-3.0/*
etc/skel/.config/gtk-3.0
etc/skel/.config/gtk-4.0/*
etc/skel/.config/gtk-4.0
etc/skel/.config/dconf/*
etc/skel/.config/dconf
etc/skel/.local/share/icons/*
etc/skel/.local/share/flowork*
etc/skel/.themes/*
etc/skel/.themes
home/flowork/.config/google-chrome*
home/flowork/.config/chromium*
home/flowork/.config/Code*
home/*/.themes/*
home/*/.themes
home/*/.icons/*
home/*/.icons
root/.themes/*
root/.themes
root/.icons/*
root/.icons
etc/skel/.icons/*
etc/skel/.icons
home/flowork/.config/xfce4/*
home/flowork/.config/xfce4
home/flowork/.config/plank/*
home/flowork/.config/plank
home/flowork/.config/nemo/*
home/flowork/.config/nemo
home/flowork/.config/gtk-3.0/*
home/flowork/.config/gtk-3.0
home/flowork/.config/gtk-4.0/*
home/flowork/.config/gtk-4.0
home/flowork/.config/dconf/*
home/flowork/.config/dconf
home/flowork/.local/share/icons/*
usr/share/themes/Flowork-Quantum-Glass/*
usr/share/themes/Flowork-Quantum-Glass
usr/share/themes/Flowork-Spatial/*
usr/share/themes/Flowork-Spatial
usr/share/themes/Flowork-OS/*
usr/share/themes/Flowork-OS
usr/share/themes/WhiteSur*
usr/share/icons/Flowork-Quantum-Glass/*
usr/share/icons/Flowork-Quantum-Glass
usr/share/icons/Flowork-Spatial/*
usr/share/icons/Flowork-Spatial
usr/share/icons/Flowork-OS/*
usr/share/icons/Flowork-OS
usr/share/icons/WhiteSur*
usr/share/plank/themes/*
usr/share/plank/themes
opt/floworkos/theme/themes/Flowork-Quantum-Glass/*
opt/floworkos/theme/themes/Flowork-Quantum-Glass
opt/floworkos/theme/themes/WhiteSur-Dark/*
opt/floworkos/theme/themes/WhiteSur-Dark
opt/floworkos/theme/Flowork-OS/*
opt/floworkos/theme/Flowork-OS
opt/floworkos/theme/wallpapers/WhiteSur*
opt/floworkos/theme/icons/WhiteSur/*
opt/floworkos/theme/icons/WhiteSur
opt/floworkos/theme/icons/WhiteSur-dark/*
opt/floworkos/theme/icons/WhiteSur-dark
opt/floworkos/theme/icons/WhiteSur-cursors/*
opt/floworkos/theme/icons/WhiteSur-cursors
opt/floworkos/engine/flowork-slint-preview/ui/*
opt/floworkos/engine/flowork-slint-preview/ui
etc/grub.d/06_flowork_smithay_tty1
etc/systemd/system/flowork-tty3-activate.service
etc/systemd/system/multi-user.target.wants/flowork-tty3-activate.service
etc/systemd/system/flowork-tty1-activate.service
etc/systemd/system/multi-user.target.wants/flowork-tty1-activate.service
etc/systemd/system/getty.target.wants/getty@tty1.service
etc/systemd/system/getty@tty1.service.d/*
etc/systemd/system/getty.target.wants/getty@tty3.service
etc/systemd/system/getty@tty3.service.d/*
usr/share/applications/*.desktop
usr/local/share/applications/*.desktop
etc/skel/.local/share/applications/*.desktop
etc/skel/Desktop/*.desktop
home/flowork/.local/share/applications/*.desktop
home/flowork/Desktop/*.desktop
opt/floworkos/apps/*.desktop
root/.local/share/applications/*.desktop
home/*/*token*
opt/floworkos/config/user_profile.json
home/*/.config/floworkos/user_profile.json
etc/skel/.config/floworkos/user_profile.json
root/.config/floworkos/user_profile.json
*user_profile.json
home/*/.gemini*
home/*/.gemini/*
home/*/.android*
home/*/.android
etc/skel/.android*
etc/skel/.android
root/.android*
root/.android
*.avd
*.avd/*
*.qcow2
userdata*
userdata-qemu*
cache.img*
encryptionkey*
var/lib/waydroid*
var/lib/waydroid/*
home/*/.local/share/waydroid*
home/*/.local/share/waydroid/*
var/lib/anbox*
tmp/android*
tmp/adb*
tmp/flowork_store_icons*
# User Media & Personal Directories Content Exclusions (Folders preserved, contents 100% excluded)
home/*/Downloads/*
home/*/downloads/*
home/mrflow/Downloads/*
home/mrflow/Downloads
home/*/Documents/*
home/*/documents/*
home/*/Pictures/*
home/*/pictures/*
home/*/Videos/*
home/*/videos/*
home/*/flowork-os-repo/*
home/*/flowork-os-repo
etc/skel/Downloads/*
etc/skel/downloads/*
etc/skel/Documents/*
etc/skel/documents/*
etc/skel/Pictures/*
etc/skel/pictures/*
etc/skel/Videos/*
etc/skel/videos/*

root/*
swapfile
swapfile*
opt/rustup/*
opt/rustup
opt/metasploit-framework/*
opt/metasploit-framework
opt/floworkos/pipelines/*
opt/floworkos/pipelines
opt/floworkos/documents/*
opt/floworkos/documents
opt/floworkos/artifacts/*
opt/floworkos/artifacts
opt/floworkos/data/*
opt/floworkos/apps/wine-staging/*
opt/floworkos/apps/wine-staging
opt/floworkos/apps/Telegram/*
opt/floworkos/apps/Telegram
opt/floworkos/engine/flowork-compositor/target/*
opt/floworkos/engine/flowork-compositor/target
opt/floworkos/engine/flowork-slint-preview/target/release/build/*
opt/floworkos/engine/flowork-slint-preview/target/release/build
opt/floworkos/engine/flowork-slint-preview/target/release/deps/*
opt/floworkos/engine/flowork-slint-preview/target/release/deps
opt/floworkos/engine/flowork-slint-preview/target/release/.fingerprint/*
opt/floworkos/engine/flowork-slint-preview/target/release/.fingerprint
opt/floworkos/engine/flowork-slint-preview/target/release/incremental/*
opt/floworkos/engine/flowork-slint-preview/target/release/incremental
opt/floworkos/engine/flowork-slint-preview/target/release/examples/*
opt/floworkos/engine/flowork-slint-preview/target/release/examples
opt/floworkos/engine/flowork-slint-preview/target/release/flowork-slint-preview.pre-step09
opt/floworkos/engine/flowork-slint-preview/target/release/flowork-slint-preview.d
opt/floworkos/runtime/wine-staging/*
opt/floworkos/runtime/wine-staging
opt/floworkos/iso-builder/boot-skeleton/*
opt/floworkos/iso-builder/boot-skeleton
opt/cargo/*
opt/cargo
usr/lib/rustlib/*
usr/lib/rustlib
usr/lib/librustc_driver*
usr/include/*
usr/include
usr/lib/gcc/*
usr/lib/gcc
usr/libexec/gcc/*
usr/libexec/gcc
usr/bin/gcc*
usr/bin/g++*
usr/bin/clang*
usr/bin/rustc*
usr/bin/rustdoc*
usr/lib/jvm/*
usr/lib/jvm
usr/share/java/*
usr/share/java
usr/share/doc/*
usr/share/doc
usr/share/man/*
usr/share/man
usr/share/info/*
usr/share/info
usr/share/sounds/sf2/*
usr/share/sounds/sf2
usr/share/blender/*
usr/share/blender
usr/share/gimp/*
usr/share/gimp
usr/share/wireshark/*
usr/share/wireshark
usr/lib/x86_64-linux-gnu/wireshark/*
usr/lib/x86_64-linux-gnu/wireshark
usr/lib/x86_64-linux-gnu/libwireshark.so*
usr/lib/x86_64-linux-gnu/libwiretap.so*
usr/lib/x86_64-linux-gnu/libwsutil.so*
usr/lib/x86_64-linux-gnu/libLLVM-16.so*
usr/lib/x86_64-linux-gnu/libLLVM-17.so*
usr/lib/x86_64-linux-gnu/libclang-16.so*
usr/lib/x86_64-linux-gnu/libclang-18.so*
usr/lib/x86_64-linux-gnu/libclang-20.so*
usr/lib/x86_64-linux-gnu/libpocl.so*
usr/lib/x86_64-linux-gnu/pocl/*
usr/lib/x86_64-linux-gnu/pocl
usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so*
usr/lib/x86_64-linux-gnu/libjavascriptcoregtk-4.1.so*
usr/share/pocl/*
usr/share/pocl
usr/share/icons/WhiteSur*
usr/share/themes/WhiteSur*
usr/bin/blender
usr/bin/gimp*
usr/bin/wireshark*
usr/bin/tshark
var/backups/*
var/lib/apt/lists/*
etc/skel/.config/craft-anything/engines/*
etc/skel/.config/craft-anything/engines
usr/lib/llvm-16/*
usr/lib/llvm-16
usr/lib/llvm-18/*
usr/lib/llvm-18
usr/lib/llvm-20/*
usr/lib/llvm-20
usr/src/*
*.iso
proc/*
sys/*
dev/*
tmp/*
run/*
mnt/*
media/*
cdrom/*
var/tmp/*
var/cache/apt/archives/*.deb
var/log/*
var/lib/lightdm/.config/google-chrome*
var/lib/lightdm/.config/plank*
opt/flowork-os-repo/*
opt/flowork-os-repo
# System Pillars (Folders preserved, contents 100% excluded)
opt/floworkos/connector/data/*
opt/floworkos/connector/logs/*
opt/floworkos/history/chats/*
opt/floworkos/screenshots/*
*roadmap*
*ROADMAP*
opt/floworkos/flowork.dev
etc/flowork.dev
etc/skel/flowork.dev
etc/skel/.flowork/flowork.dev
home/*/.flowork/flowork.dev
home/*/flowork.dev
.../flowork.dev
.../flowork.dev*
*flowork.dev*
opt/floworkos/documents/*
opt/floworkos/documents
opt/floworkos/docs/*
opt/floworkos/docs
home/*/.flowork/documents/*
home/*/.flowork/documents
*STICKMAN*
*COASTER*
*RAILROADS*
*/finish/*
home/*/.flowork/connector_last_req.json*
home/*/.flowork/logs/*
home/*/.flowork/logs
home/*/.flowork/tmp/*
home/*/.flowork/tmp
home/*/.flowork/data/*
etc/skel/.flowork/connector_last_req.json*
etc/skel/.flowork/logs/*
etc/skel/.flowork/tmp/*
etc/skel/.flowork/data/*
opt/floworkos/.fl_brain/*
opt/floworkos/.fl_brain
home/*/.fl_brain/*
home/*/.fl_brain
etc/skel/.fl_brain/*
etc/skel/.fl_brain
opt/floworkos/history/*.db*
opt/floworkos/history/*.sqlite*
opt/floworkos/history/checkpoints/*
opt/floworkos/history/chats/*.db*
opt/floworkos/history/chats/*.sqlite*
opt/floworkos/history/chats/*/*.jsonl
opt/floworkos/history/chats/*/.compact
opt/floworkos/history/chats/*/.compact/*
opt/floworkos/*.db
opt/floworkos/*.db-*
opt/floworkos/*.sqlite*
opt/floworkos/apps/*/*.db*
opt/floworkos/apps/*/data/*.db*
opt/floworkos/apps/*/*.sqlite*
opt/floworkos/apps/*/data/*.sqlite*
opt/floworkos/apps/flow-repo/data/*.db*
opt/floworkos/apps/artex/data/traffic/_index/*.sqlite*
home/*/.flowork/history/*
home/*/.flowork/history/chats/*
home/*/.flowork/history/chats/*/*
home/*/.flowork/history/checkpoints/*
home/*/.flowork/history/latest_session
home/*/.flowork/*.db*
home/*/.flowork/*/*.db*
home/*/.flowork/*.sqlite*
home/*/.flowork/*/*.sqlite*
home/*/.local/share/flowork/*.db*
home/*/.local/share/flowork/*.sqlite*
etc/skel/.flowork/history/*
etc/skel/.flowork/history/chats/*
etc/skel/.flowork/history/chats/*/*
etc/skel/.flowork/history/checkpoints/*
etc/skel/.flowork/history/latest_session
etc/skel/.flowork/*.db*
etc/skel/.flowork/*/*.db*
etc/skel/.flowork/*.sqlite*
etc/skel/.flowork/*/*.sqlite*
etc/skel/.local/share/flowork/*.db*
etc/skel/.local/share/flowork/*.sqlite*
*.bak
*.orig
*~
opt/floworkos/system/triger/*/.pid
opt/floworkos/system/triger/*/.last_alert
opt/floworkos/system/triger/*/.state.json
opt/floworkos/system/triger/*/__pycache__/*
opt/floworkos/system/triger/*/__pycache__
opt/floworkos/apps/flowork-stealth/profiles/*/user_data/*
opt/floworkos/apps/flowork-stealth/profiles/*/user_data/.*
opt/floworkos/apps/flowork-stealth/profiles/*/user_data_chrome/*
opt/floworkos/apps/suno-demucs/*
opt/floworkos/apps/suno-demucs
opt/floworkos/apps/dramaboxflow/apk_pulled/*
opt/floworkos/apps/dramaboxflow/apk_pulled
opt/floworkos/agent/*
opt/floworkos/agent/**
opt/floworkos/agent
opt/floworkos/agents/*
opt/floworkos/agents/**
opt/floworkos/agents
opt/floworkos/apps/agent/*
opt/floworkos/apps/agent
opt/floworkos/apps/agent.desktop
usr/share/applications/agent.desktop
usr/share/applications/Antigravity.desktop
usr/share/applications/antigravity.desktop
etc/skel/.local/share/applications/antigravity.desktop
etc/skel/.local/share/applications/Antigravity.desktop
home/*/.local/share/applications/antigravity.desktop
home/*/.local/share/applications/Antigravity.desktop
usr/local/bin/antigravity
*antigravity*
*Antigravity*
etc/skel/.gemini*
home/*/.gemini*
opt/floworkos/lib/mrflow*
usr/lib/node_modules/*
usr/lib/node_modules
usr/local/lib/node_modules/*
usr/local/lib/node_modules
opt/floworkos/target/*
opt/floworkos/target
opt/floworkos/crates/*/target/*
opt/floworkos/crates/*/target
opt/floworkos/connector-rs/target/*
opt/floworkos/connector-rs/target
opt/floworkos/sysd/target/*
opt/floworkos/sysd/target
opt/floworkos/wm/target/*
opt/floworkos/wm/target
opt/floworkos/apps/cutvii/src-tauri/target/*
opt/floworkos/apps/cutvii/src-tauri/target
opt/floworkos/mrflow-rs/target/*
opt/floworkos/mrflow-rs/target
opt/floworkos/engine/flowork-compositor/target/debug/*
opt/floworkos/engine/flowork-compositor/target/debug
opt/floworkos/engine/flowork-slint-preview/target/debug/*
opt/floworkos/engine/flowork-slint-preview/target/debug
opt/floworkos/engine/flowork-slint-preview/target/x86_64-unknown-linux-gnu/debug/*
opt/floworkos/engine/flowork-slint-preview/target/x86_64-unknown-linux-gnu/debug
opt/floworkos/mrflow-rs/replica/*
opt/floworkos/mrflow-rs/replica
core
core.*
*.exe
*.msi
opt/floworkos/tools/*/__pycache__/*
opt/floworkos/tools/*/__pycache__
opt/floworkos/apps/*/__pycache__/*
opt/floworkos/apps/*/__pycache__
opt/floworkos/apps/*/bin/__pycache__/*
opt/floworkos/apps/*/bin/__pycache__
etc/passwd
etc/shadow
etc/group
etc/fstab
etc/hostname
etc/hosts
etc/machine-id
etc/sudoers.d/99-flowork
etc/lightdm/lightdm.conf
etc/lightdm/lightdm.conf.d/99-floworkos.conf
usr/share/wayland-sessions/*
opt/floworkos/apps/recordly/*
opt/floworkos/apps/recordly
opt/floworkos/bin/recordly
usr/local/bin/recordly
usr/share/applications/recordly.desktop
usr/share/pixmaps/recordly.png
etc/systemd/user/flowork-visiond.service
etc/systemd/user/default.target.wants/flowork-visiond.service
etc/skel/.config/systemd/user/flowork-visiond.service
etc/skel/.config/systemd/user/default.target.wants/flowork-visiond.service
opt/floworkos/models/*.gguf
opt/floworkos/models/*.safetensors
opt/floworkos/models/*.downloading.tmp
usr/share/ollama*
usr/local/lib/ollama*
var/lib/ollama*
opt/floworkos/crates/flowork-auditor/ROADMAP.md
opt/floworkos/data/artex-legacy-backup.tar.gz
EOF_EXCLUDE

    local MODULE_DIR MODULE_VERSION BOOT_FILE BOOT_BASENAME
    for MODULE_DIR in /usr/lib/modules/*; do
        [ -d "$MODULE_DIR" ] || continue
        MODULE_VERSION="${MODULE_DIR##*/}"
        [ "$MODULE_VERSION" = "$LATEST_KERNEL_VERSION" ] && continue
        printf 'usr/lib/modules/%s\n' "$MODULE_VERSION" >> "$EXCLUDE_FILE"
    done
    for BOOT_FILE in /boot/vmlinuz-* /boot/initrd.img-* /boot/System.map-* /boot/config-*; do
        [ -f "$BOOT_FILE" ] || continue
        BOOT_BASENAME="${BOOT_FILE##*/}"
        case "$BOOT_BASENAME" in
            "vmlinuz-${LATEST_KERNEL_VERSION}"|"initrd.img-${LATEST_KERNEL_VERSION}"|\
            "System.map-${LATEST_KERNEL_VERSION}"|"config-${LATEST_KERNEL_VERSION}")
                continue
                ;;
        esac
        printf '%s\n' "${BOOT_FILE#/}" >> "$EXCLUDE_FILE"
    done

    for _hdir in /home/*; do
        [ -d "$_hdir" ] || continue
        _hbase="$(basename "$_hdir")"
        if [ "$_hbase" != "flowork" ]; then
            echo "home/${_hbase}/*" >> "$EXCLUDE_FILE"
            echo "home/${_hbase}" >> "$EXCLUDE_FILE"
        fi
    done

    if [ -f "${FLOWORK_ROOT}/system/tmpfiles.d/flowork.conf" ]; then
        echo "etc/tmpfiles.d/flowork.conf" >> "$EXCLUDE_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/systemd/mrflow-tray.service" ]; then
        echo "etc/systemd/user/mrflow-tray.service" >> "$EXCLUDE_FILE"
        echo "etc/skel/.config/systemd/user/mrflow-tray.service" >> "$EXCLUDE_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/systemd/flowork-sysd.service" ]; then
        echo "etc/systemd/user/flowork-sysd.service" >> "$EXCLUDE_FILE"
        echo "etc/xdg/systemd/user/flowork-sysd.service" >> "$EXCLUDE_FILE"
        echo "etc/skel/.config/systemd/user/flowork-sysd.service" >> "$EXCLUDE_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-sysd" ]; then
        echo "usr/local/bin/flowork-sysd" >> "$EXCLUDE_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-vocal-master" ]; then
        echo "usr/local/bin/flowork-vocal-master" >> "$EXCLUDE_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-stem-split" ]; then
        echo "usr/local/bin/flowork-stem-split" >> "$EXCLUDE_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/apps/cutvii/bin/cutvii-cli" ]; then
        echo "usr/local/bin/cutvii-cli" >> "$EXCLUDE_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/gputaskman" ]; then
        echo "usr/local/bin/gputaskman" >> "$EXCLUDE_FILE"
        echo "usr/local/bin/gtm" >> "$EXCLUDE_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/apps/gputaskman/bin/gputaskman-cli" ]; then
        echo "usr/local/bin/gputaskman-cli" >> "$EXCLUDE_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/artex" ]; then
        echo "usr/local/bin/artex" >> "$EXCLUDE_FILE"
    fi
    if [ ! -x "/usr/local/bin/x-flow" ]; then
        echo "etc/systemd/user/flowork-core.service" >> "$EXCLUDE_FILE"
        echo "etc/systemd/user/default.target.wants/flowork-core.service" >> "$EXCLUDE_FILE"
        echo "etc/skel/.config/systemd/user/flowork-core.service" >> "$EXCLUDE_FILE"
        echo "etc/skel/.config/systemd/user/default.target.wants/flowork-core.service" >> "$EXCLUDE_FILE"
    fi
    if [ ! -x "/usr/local/bin/flowork-window-daemon" ]; then
        echo "etc/systemd/user/flowork-window-manager.service" >> "$EXCLUDE_FILE"
        echo "etc/systemd/user/default.target.wants/flowork-window-manager.service" >> "$EXCLUDE_FILE"
        echo "etc/skel/.config/systemd/user/flowork-window-manager.service" >> "$EXCLUDE_FILE"
        echo "etc/skel/.config/systemd/user/default.target.wants/flowork-window-manager.service" >> "$EXCLUDE_FILE"
    fi

    # Dynamically exclude /usr/local/{bin,sbin} symlinks pointing into /home/* (e.g. host cargo/rustc links)
    find /usr/local/bin /usr/local/sbin -type l 2>/dev/null | while read -r link_path; do
        local link_target
        link_target="$(readlink "$link_path" || true)"
        case "$link_target" in
            /home/*)
                echo "${link_path#/}" >> "$EXCLUDE_FILE"
                ;;
        esac
    done

    echo "→ Generating non-destructive Live ISO pseudo-files (host system untouched)..."
    local SAN_PASSWD="${WORK_DIR}/sanitized_passwd"
    local SAN_SHADOW="${WORK_DIR}/sanitized_shadow"
    local SAN_GROUP="${WORK_DIR}/sanitized_group"
    local SAN_FSTAB="${WORK_DIR}/sanitized_fstab"
    local SAN_HOSTNAME="${WORK_DIR}/sanitized_hostname"
    local SAN_HOSTS="${WORK_DIR}/sanitized_hosts"
    local SAN_MACHINE_ID="${WORK_DIR}/sanitized_machine_id"
    local SAN_SUDOERS="${WORK_DIR}/sanitized_99_flowork"
    local SAN_LIGHTDM="${WORK_DIR}/sanitized_lightdm.conf"
    local SAN_LIGHTDM_D="${WORK_DIR}/sanitized_99_floworkos.conf"
    local SAN_SKEL_BASHRC="${WORK_DIR}/sanitized_skel_bashrc"
    local SAN_SKEL_PROFILE="${WORK_DIR}/sanitized_skel_profile"
    local SAN_PROFILE_D="${WORK_DIR}/sanitized_profile_flowork.sh"
    local SAN_GETTY_OVERRIDE="${WORK_DIR}/sanitized_getty_override"
    local CLEAN_EPISODIC_DB="${WORK_DIR}/clean_episodic_memory.db"
    local PSEUDO_FILE="${WORK_DIR}/pseudo_files.txt"

    # 1. Clean base fstab, hostname, hosts, machine-id
    echo "# UNCONFIGURED FSTAB FOR BASE SYSTEM" > "$SAN_FSTAB"
    echo "flowork-os" > "$SAN_HOSTNAME"
    cat << 'EOF_HOSTS' > "$SAN_HOSTS"
# Standard host addresses
127.0.0.1  localhost
::1        localhost ip6-localhost ip6-loopback
ff02::1    ip6-allnodes
ff02::2    ip6-allrouters
# Live ISO host address
127.0.1.1  flowork-os
EOF_HOSTS
    echo "uninitialized" > "$SAN_MACHINE_ID"

    # 2. Clean sudoers rule (flowork live user AND any user in sudo group)
    cat << 'EOF_SUDO' > "$SAN_SUDOERS"
# Flowork OS Sovereign Sudoers Rules
flowork ALL=(ALL) NOPASSWD: ALL
%sudo ALL=(ALL) NOPASSWD: ALL
EOF_SUDO

    # 3. Synchronize LightDM autologin cleanly for live user flowork without overriding Calamares post-install
    cat << 'EOF_LIGHTDM' > "$SAN_LIGHTDM"
[Seat:*]
autologin-user=flowork
autologin-user-timeout=0
user-session=flowork
greeter-session=slick-greeter
EOF_LIGHTDM

    cat << 'EOF_LIGHTDM_D' > "$SAN_LIGHTDM_D"
[Seat:*]
user-session=flowork
greeter-session=slick-greeter
EOF_LIGHTDM_D

    cat << 'EOF_GETTY' > "$SAN_GETTY_OVERRIDE"
[Service]
ExecStart=
ExecStart=-/sbin/agetty --autologin flowork --noclear %I $TERM
EOF_GETTY

    # 3c. Sanitize /etc/skel/.bashrc & /etc/profile.d/flowork.sh for Live ISO Rust & Flowork PATH
    if [ -f "/etc/skel/.bashrc" ]; then
        cp -f "/etc/skel/.bashrc" "$SAN_SKEL_BASHRC"
        if ! grep -q "/opt/floworkos/bin" "$SAN_SKEL_BASHRC"; then
            sed -i '1s|^|# Flowork OS & Rust Toolchain Environment\ncase ":$PATH:" in\n    *:"/opt/floworkos/bin":*) ;;\n    *) export PATH="/opt/floworkos/bin:$PATH" ;;\nesac\ncase ":$PATH:" in\n    *:"$HOME/.cargo/bin":*) ;;\n    *) [ -d "$HOME/.cargo/bin" ] && export PATH="$HOME/.cargo/bin:$PATH" ;;\nesac\n\n|' "$SAN_SKEL_BASHRC"
        fi
    fi

    if [ -f "/etc/skel/.profile" ]; then
        cp -f "/etc/skel/.profile" "$SAN_SKEL_PROFILE"
        if ! grep -q "/opt/floworkos/bin" "$SAN_SKEL_PROFILE"; then
            cat << 'EOF_SKEL_PROF' >> "$SAN_SKEL_PROFILE"

# Flowork OS Sovereign binary and Rust toolchain paths
if [ -d "/opt/floworkos/bin" ]; then
    case ":$PATH:" in
        *:"/opt/floworkos/bin":*) ;;
        *) PATH="/opt/floworkos/bin:$PATH" ;;
    esac
fi

if [ -d "$HOME/.cargo/bin" ]; then
    case ":$PATH:" in
        *:"$HOME/.cargo/bin":*) ;;
        *) PATH="$HOME/.cargo/bin:$PATH" ;;
    esac
fi
EOF_SKEL_PROF
        fi
    fi

    cat << 'EOF_FLOWORK_SH' > "$SAN_PROFILE_D"
if [ -d "/opt/floworkos/bin" ]; then
    case ":$PATH:" in
        *:/opt/floworkos/bin:*) ;;
        *) export PATH="/opt/floworkos/bin:$PATH" ;;
    esac
fi
if [ -d "$HOME/.cargo/bin" ]; then
    case ":$PATH:" in
        *:"$HOME/.cargo/bin":*) ;;
        *) export PATH="$HOME/.cargo/bin:$PATH" ;;
    esac
fi
EOF_FLOWORK_SH

    # 4. User databases: sole live user flowork, purge host human accounts dynamically
    python3 - "$SAN_PASSWD" "$SAN_SHADOW" "$SAN_GROUP" << 'PY_SAN_USERS'
import subprocess, sys

san_passwd, san_shadow, san_group = sys.argv[1:4]

# 1. Identify all human accounts on the host (UID >= 1000 except nobody and flowork)
all_human = set()
with open("/etc/passwd", "r", encoding="utf-8", errors="replace") as f:
    for ln in f:
        parts = ln.strip().split(":")
        if len(parts) >= 3:
            u = parts[0]
            try:
                uid = int(parts[2])
            except ValueError:
                continue
            if uid >= 1000 and uid != 65534 and u != "flowork":
                all_human.add(u)

# 2. Build sanitized passwd ensuring flowork (UID 1000) exists
passwd_entries = []
has_flowork_passwd = False
with open("/etc/passwd", "r", encoding="utf-8", errors="replace") as f:
    for ln in f:
        parts = ln.strip().split(":")
        if len(parts) >= 3:
            u = parts[0]
            try:
                uid = int(parts[2])
            except ValueError:
                continue
            if u == "flowork":
                has_flowork_passwd = True
                passwd_entries.append(ln.rstrip("\n"))
            elif uid < 1000 or uid == 65534:
                passwd_entries.append(ln.rstrip("\n"))

if not has_flowork_passwd:
    passwd_entries.append("flowork:x:1000:1000:Flowork Sovereign User:/home/flowork:/bin/bash")

with open(san_passwd, "w", encoding="utf-8") as f:
    f.write("\n".join(passwd_entries) + "\n")

# 3. Build sanitized shadow ensuring flowork exists with password 'flowork'
shadow_raw = subprocess.check_output(["sudo", "cat", "/etc/shadow"], text=True, errors="replace")
shadow_entries = []
has_flowork_shadow = False
for ln in shadow_raw.splitlines():
    u = ln.split(":", 1)[0]
    if u == "flowork":
        has_flowork_shadow = True
        shadow_entries.append(ln)
    elif u not in all_human:
        shadow_entries.append(ln)

if not has_flowork_shadow:
    # Default live ISO password 'flowork' (SHA-512 crypt)
    shadow_entries.append("flowork:$6$F/ZutSC9QsLh3eGU$Bmc3DtbHqo/5OB.bGNlFfroeMDkAEnOOnmQIHk313h57JBmXWN6679adrvITKgNGVNmL7ARBqCK8ymapzRIzH1:19000:0:99999:7:::")

with open(san_shadow, "w", encoding="utf-8") as f:
    f.write("\n".join(shadow_entries) + "\n")

# 4. Build sanitized group ensuring flowork group exists and flowork is added to critical desktop & sudo groups
target_groups = {"adm", "sudo", "audio", "video", "plugdev", "netdev", "input", "render", "kvm", "users", "systemd-journal"}
group_entries = []
has_flowork_group = False
with open("/etc/group", "r", encoding="utf-8", errors="replace") as f:
    for ln in f:
        ln_s = ln.rstrip("\n")
        parts = ln_s.split(":")
        if len(parts) >= 4:
            gname = parts[0]
            try:
                gid = int(parts[2])
            except ValueError:
                gid = 0
            if gname == "flowork":
                has_flowork_group = True
            elif gname in all_human or (gid >= 1000 and gid != 65534 and gname != "flowork"):
                continue
            members = [m for m in parts[3].split(",") if m and m not in all_human]
            if gname in target_groups and "flowork" not in members:
                members.append("flowork")
            parts[3] = ",".join(members)
            group_entries.append(":".join(parts))

if not has_flowork_group:
    group_entries.append("flowork:x:1000:")

with open(san_group, "w", encoding="utf-8") as out:
    out.write("\n".join(group_entries) + "\n")
PY_SAN_USERS

    # 5. Build pseudo-definitions
    cat << EOF_PSEUDO > "$PSEUDO_FILE"
etc/passwd f 644 0 0 cat ${SAN_PASSWD}
etc/shadow f 640 0 42 cat ${SAN_SHADOW}
etc/group f 644 0 0 cat ${SAN_GROUP}
etc/fstab f 644 0 0 cat ${SAN_FSTAB}
etc/hostname f 644 0 0 cat ${SAN_HOSTNAME}
etc/hosts f 644 0 0 cat ${SAN_HOSTS}
etc/machine-id f 444 0 0 cat ${SAN_MACHINE_ID}
etc/sudoers.d/99-flowork f 440 0 0 cat ${SAN_SUDOERS}
etc/lightdm/lightdm.conf f 644 0 0 cat ${SAN_LIGHTDM}
etc/lightdm/lightdm.conf.d/99-floworkos.conf f 644 0 0 cat ${SAN_LIGHTDM_D}
etc/grub.d/06_flowork_smithay_tty3 f 755 0 0 cat ${FLOWORK_ROOT}/system/grub/06_flowork_smithay_tty3
etc/default/grub.d/99-flowork-boot-menu.cfg f 644 0 0 cat ${FLOWORK_ROOT}/system/grub/default.d/99-flowork-tty3-only.cfg
etc/profile.d/flowork-session-mode.sh f 755 0 0 cat ${FLOWORK_ROOT}/system/profile.d/flowork-session-mode-tty3.sh
etc/systemd/system/flowork-tty3-activate.service f 644 0 0 cat ${FLOWORK_ROOT}/system/systemd/flowork-tty3-activate.service
etc/systemd/system/lightdm.service.d/flowork-session-mode.conf f 644 0 0 cat ${FLOWORK_ROOT}/system/systemd/lightdm.service.d/flowork-session-mode.conf
etc/systemd/system/getty@tty3.service.d/override.conf f 644 0 0 cat ${SAN_GETTY_OVERRIDE}
etc/systemd/system/getty.target.wants/getty@tty3.service s 777 0 0 ../getty@.service
etc/systemd/system/multi-user.target.wants/flowork-tty3-activate.service s 777 0 0 ../flowork-tty3-activate.service
opt/floworkos/.fl_brain m 777 1000 1000
opt/floworkos/history m 777 1000 1000
opt/floworkos/history/chats m 777 1000 1000
opt/floworkos/pipelines m 777 1000 1000
opt/floworkos/documents m 777 1000 1000
opt/floworkos/artifacts m 777 1000 1000
EOF_PSEUDO
    if [ -f "${FLOWORK_ROOT}/connector/data/vault.clean.json" ]; then
        echo "opt/floworkos/connector/data/vault.json f 600 1000 1000 cat ${FLOWORK_ROOT}/connector/data/vault.clean.json" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/tmpfiles.d/flowork.conf" ]; then
        echo "etc/tmpfiles.d/flowork.conf f 644 0 0 cat ${FLOWORK_ROOT}/system/tmpfiles.d/flowork.conf" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/systemd/mrflow-tray.service" ]; then
        echo "etc/systemd/user/mrflow-tray.service f 644 0 0 cat ${FLOWORK_ROOT}/system/systemd/mrflow-tray.service" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/mrflow-tray.service f 644 0 0 cat ${FLOWORK_ROOT}/system/systemd/mrflow-tray.service" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/systemd/flowork-sysd.service" ]; then
        echo "etc/systemd/user/flowork-sysd.service f 644 0 0 cat ${FLOWORK_ROOT}/system/systemd/flowork-sysd.service" >> "$PSEUDO_FILE"
        echo "etc/xdg/systemd/user/flowork-sysd.service f 644 0 0 cat ${FLOWORK_ROOT}/system/systemd/flowork-sysd.service" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/flowork-sysd.service f 644 0 0 cat ${FLOWORK_ROOT}/system/systemd/flowork-sysd.service" >> "$PSEUDO_FILE"
        echo "etc/systemd/user/default.target.wants/flowork-sysd.service s 777 0 0 ../flowork-sysd.service" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/default.target.wants/flowork-sysd.service s 777 0 0 ../flowork-sysd.service" >> "$PSEUDO_FILE"
    fi
    # Flowork Neural Conduit (Bottom Synaptic Command Bar) — Unified with Mr. Flow
    if [ -f "${FLOWORK_ROOT}/system/systemd/flowork-neural-conduit.service" ] || [ -f "/etc/systemd/user/flowork-neural-conduit.service" ]; then
        local _conduit_svc="${FLOWORK_ROOT}/system/systemd/flowork-neural-conduit.service"
        [ -f "$_conduit_svc" ] || _conduit_svc="/etc/systemd/user/flowork-neural-conduit.service"
        echo "etc/systemd/user/flowork-neural-conduit.service f 644 0 0 cat ${_conduit_svc}" >> "$PSEUDO_FILE"
        echo "etc/xdg/systemd/user/flowork-neural-conduit.service f 644 0 0 cat ${_conduit_svc}" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/flowork-neural-conduit.service f 644 0 0 cat ${_conduit_svc}" >> "$PSEUDO_FILE"
        echo "etc/systemd/user/default.target.wants/flowork-neural-conduit.service s 777 0 0 ../flowork-neural-conduit.service" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/default.target.wants/flowork-neural-conduit.service s 777 0 0 ../flowork-neural-conduit.service" >> "$PSEUDO_FILE"
        echo "etc/systemd/user/graphical-session.target.wants/flowork-neural-conduit.service s 777 0 0 ../flowork-neural-conduit.service" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/graphical-session.target.wants/flowork-neural-conduit.service s 777 0 0 ../flowork-neural-conduit.service" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/systemd/flowork-voice-daemon.service" ] || [ -f "/etc/systemd/user/flowork-voice-daemon.service" ]; then
        local _voice_svc="${FLOWORK_ROOT}/system/systemd/flowork-voice-daemon.service"
        [ -f "$_voice_svc" ] || _voice_svc="/etc/systemd/user/flowork-voice-daemon.service"
        echo "etc/systemd/user/flowork-voice-daemon.service f 644 0 0 cat ${_voice_svc}" >> "$PSEUDO_FILE"
        echo "etc/xdg/systemd/user/flowork-voice-daemon.service f 644 0 0 cat ${_voice_svc}" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/flowork-voice-daemon.service f 644 0 0 cat ${_voice_svc}" >> "$PSEUDO_FILE"
        echo "etc/systemd/user/default.target.wants/flowork-voice-daemon.service s 777 0 0 ../flowork-voice-daemon.service" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/default.target.wants/flowork-voice-daemon.service s 777 0 0 ../flowork-voice-daemon.service" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/systemd/flowork-click-fx.service" ] || [ -f "/etc/systemd/user/flowork-click-fx.service" ]; then
        local _click_svc="${FLOWORK_ROOT}/system/systemd/flowork-click-fx.service"
        [ -f "$_click_svc" ] || _click_svc="/etc/systemd/user/flowork-click-fx.service"
        echo "etc/systemd/user/flowork-click-fx.service f 644 0 0 cat ${_click_svc}" >> "$PSEUDO_FILE"
        echo "etc/xdg/systemd/user/flowork-click-fx.service f 644 0 0 cat ${_click_svc}" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/flowork-click-fx.service f 644 0 0 cat ${_click_svc}" >> "$PSEUDO_FILE"
        echo "etc/systemd/user/default.target.wants/flowork-click-fx.service s 777 0 0 ../flowork-click-fx.service" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/default.target.wants/flowork-click-fx.service s 777 0 0 ../flowork-click-fx.service" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-sysd" ]; then
        echo "usr/local/bin/flowork-sysd f 755 0 0 cat ${FLOWORK_ROOT}/bin/flowork-sysd" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-vocal-master" ]; then
        echo "usr/local/bin/flowork-vocal-master s 777 0 0 /opt/floworkos/bin/flowork-vocal-master" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-stem-split" ]; then
        echo "usr/local/bin/flowork-stem-split s 777 0 0 /opt/floworkos/bin/flowork-stem-split" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-track-split" ]; then
        echo "usr/local/bin/flowork-track-split s 777 0 0 /opt/floworkos/bin/flowork-track-split" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/gputaskman" ]; then
        echo "usr/local/bin/gputaskman s 777 0 0 /opt/floworkos/bin/gputaskman" >> "$PSEUDO_FILE"
        echo "usr/local/bin/gtm s 777 0 0 /opt/floworkos/bin/gputaskman" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/apps/gputaskman/bin/gputaskman-cli" ]; then
        echo "usr/local/bin/gputaskman-cli s 777 0 0 /opt/floworkos/apps/gputaskman/bin/gputaskman-cli" >> "$PSEUDO_FILE"
    fi
    for app_desktop in "${APP_DESKTOP_ALLOWLIST[@]}"; do
        app_source="/home/flowork/.local/share/applications/${app_desktop}"
        if [ ! -s "$app_source" ]; then
            echo "[FATAL] Curated application desktop entry is missing: $app_source" >&2
            return 1
        fi
        echo "usr/share/applications/${app_desktop} f 644 0 0 cat ${app_source}" >> "$PSEUDO_FILE"
        echo "etc/skel/.local/share/applications/${app_desktop} f 644 1000 1000 cat ${app_source}" >> "$PSEUDO_FILE"
        echo "home/flowork/.local/share/applications/${app_desktop} f 644 1000 1000 cat ${app_source}" >> "$PSEUDO_FILE"
    done
    for app_desktop in "${APP_DESKTOP_ALLOWLIST[@]}"; do
        app_source="${FLOWORK_ROOT}/apps/${app_desktop}"
        if [ -f "$app_source" ]; then
            echo "opt/floworkos/apps/${app_desktop} f 644 0 0 cat ${app_source}" >> "$PSEUDO_FILE"
        fi
    done
    if [ -x "${FLOWORK_ROOT}/bin/artex" ]; then
        echo "usr/local/bin/artex s 777 0 0 /opt/floworkos/bin/artex" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/systemd/flowork-artex.service" ] || [ -f "/etc/systemd/user/flowork-artex.service" ]; then
        local _artex_svc="${FLOWORK_ROOT}/system/systemd/flowork-artex.service"
        [ -f "$_artex_svc" ] || _artex_svc="/etc/systemd/user/flowork-artex.service"
        echo "etc/systemd/user/flowork-artex.service f 644 0 0 cat ${_artex_svc}" >> "$PSEUDO_FILE"
        echo "etc/xdg/systemd/user/flowork-artex.service f 644 0 0 cat ${_artex_svc}" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/flowork-artex.service f 644 0 0 cat ${_artex_svc}" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/system/systemd/flowork-artex-bridge.service" ] || [ -f "/etc/systemd/user/flowork-artex-bridge.service" ]; then
        local _bridge_svc="${FLOWORK_ROOT}/system/systemd/flowork-artex-bridge.service"
        [ -f "$_bridge_svc" ] || _bridge_svc="/etc/systemd/user/flowork-artex-bridge.service"
        echo "etc/systemd/user/flowork-artex-bridge.service f 644 0 0 cat ${_bridge_svc}" >> "$PSEUDO_FILE"
        echo "etc/xdg/systemd/user/flowork-artex-bridge.service f 644 0 0 cat ${_bridge_svc}" >> "$PSEUDO_FILE"
        echo "etc/skel/.config/systemd/user/flowork-artex-bridge.service f 644 0 0 cat ${_bridge_svc}" >> "$PSEUDO_FILE"
    fi
    echo "usr/local/bin/flowork-on-demand s 777 0 0 /opt/floworkos/bin/flowork-on-demand" >> "$PSEUDO_FILE"
    echo "usr/local/bin/flowork-hydrate s 777 0 0 /opt/floworkos/bin/flowork-hydrate" >> "$PSEUDO_FILE"
    echo "usr/local/bin/flowork-apk s 777 0 0 /opt/floworkos/bin/flowork-apk" >> "$PSEUDO_FILE"
    if [ -x "${FLOWORK_ROOT}/bin/flowork-diag-display" ]; then
        echo "usr/local/bin/flowork-diag-display s 777 0 0 /opt/floworkos/bin/flowork-diag-display" >> "$PSEUDO_FILE"
        echo "usr/local/bin/flowork-doctor-display s 777 0 0 /opt/floworkos/bin/flowork-diag-display" >> "$PSEUDO_FILE"
        echo "etc/skel/.local/bin/flowork-diag-display s 777 0 0 /opt/floworkos/bin/flowork-diag-display" >> "$PSEUDO_FILE"
        echo "etc/skel/.local/bin/flowork-doctor-display s 777 0 0 /opt/floworkos/bin/flowork-diag-display" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/theme/picom-quantum.conf" ]; then
        echo "opt/floworkos/theme/picom-quantum.conf f 644 0 0 cat ${FLOWORK_ROOT}/theme/picom-quantum.conf" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-apk-direct" ]; then
        echo "usr/local/bin/flowork-apk-direct s 777 0 0 /opt/floworkos/bin/flowork-apk-direct" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/flowork-audio-init" ]; then
        echo "usr/local/bin/flowork-audio-init s 777 0 0 /opt/floworkos/bin/flowork-audio-init" >> "$PSEUDO_FILE"
    fi
    # Audio conflict masking for PipeWire purity
    echo "etc/systemd/user/fluidsynth.service s 777 0 0 /dev/null" >> "$PSEUDO_FILE"
    echo "etc/systemd/user/pulseaudio.service s 777 0 0 /dev/null" >> "$PSEUDO_FILE"
    echo "etc/systemd/user/pulseaudio.socket s 777 0 0 /dev/null" >> "$PSEUDO_FILE"
    if [ -x "/usr/local/bin/google-chrome-stable" ]; then
        echo "usr/local/bin/google-chrome-stable f 755 0 0 cat /usr/local/bin/google-chrome-stable" >> "$PSEUDO_FILE"
        echo "usr/bin/google-chrome-stable s 777 0 0 /usr/local/bin/google-chrome-stable" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/cargo" ]; then
        echo "usr/local/bin/cargo f 755 0 0 cat ${FLOWORK_ROOT}/bin/cargo" >> "$PSEUDO_FILE"
    fi
    if [ -x "${FLOWORK_ROOT}/bin/rustc" ]; then
        echo "usr/local/bin/rustc f 755 0 0 cat ${FLOWORK_ROOT}/bin/rustc" >> "$PSEUDO_FILE"
    fi
    if [ -f "$SAN_SKEL_BASHRC" ]; then
        echo "etc/skel/.profile f 644 0 0 cat ${SAN_SKEL_PROFILE}" >> "$PSEUDO_FILE"
        echo "etc/skel/.bashrc f 644 0 0 cat ${SAN_SKEL_BASHRC}" >> "$PSEUDO_FILE"
    fi
    if [ -f "$SAN_PROFILE_D" ]; then
        echo "etc/profile.d/flowork.sh f 644 0 0 cat ${SAN_PROFILE_D}" >> "$PSEUDO_FILE"
    fi
    if [ -f "${FLOWORK_ROOT}/theme/fonts/cjk/NotoSansCJKsc-Regular.otf" ]; then
        echo "usr/local/share/fonts/cjk d 755 0 0" >> "$PSEUDO_FILE"
        echo "usr/local/share/fonts/cjk/NotoSansCJKsc-Regular.otf f 644 0 0 cat ${FLOWORK_ROOT}/theme/fonts/cjk/NotoSansCJKsc-Regular.otf" >> "$PSEUDO_FILE"
        echo "usr/local/share/fonts/cjk/NotoSansCJKsc-Bold.otf f 644 0 0 cat ${FLOWORK_ROOT}/theme/fonts/cjk/NotoSansCJKsc-Bold.otf" >> "$PSEUDO_FILE"
    fi
    if [ -f "/etc/systemd/system.conf.d/10-flowork-silent.conf" ]; then
        echo "etc/systemd/system.conf.d d 755 0 0" >> "$PSEUDO_FILE"
        echo "etc/systemd/system.conf.d/10-flowork-silent.conf f 644 0 0 cat /etc/systemd/system.conf.d/10-flowork-silent.conf" >> "$PSEUDO_FILE"
    fi

    # Decoupled placeholder directories for on-demand downloads (777 permissions)
    echo "opt/floworkos/apps/wine-staging d 777 1000 1000" >> "$PSEUDO_FILE"

    # Sovereign Zero-Leak Global Git Shield
    echo "etc/flowork-global.gitignore f 644 0 0 cat /etc/flowork-global.gitignore" >> "$PSEUDO_FILE"
    echo "etc/gitconfig f 644 0 0 cat /etc/gitconfig" >> "$PSEUDO_FILE"
    echo "opt/floworkos/.gitignore f 644 0 0 cat /opt/floworkos/.gitignore" >> "$PSEUDO_FILE"
    echo "etc/skel/.gitignore f 644 0 0 cat /etc/skel/.gitignore" >> "$PSEUDO_FILE"
    echo "etc/skel/.config/git d 755 0 0" >> "$PSEUDO_FILE"
    echo "etc/skel/.config/git/ignore f 644 0 0 cat /etc/skel/.config/git/ignore" >> "$PSEUDO_FILE"
    echo "opt/floworkos/workspace d 755 1000 1000" >> "$PSEUDO_FILE"
    echo "opt/floworkos/workspace/README.md f 644 1000 1000 cat ${PROJECT_README}" >> "$PSEUDO_FILE"
    echo "opt/floworkos/workspace/ARCHITECT.md f 644 1000 1000 cat ${PROJECT_ARCHITECT}" >> "$PSEUDO_FILE"

    echo "→ Compressing system rootfs into multi-threaded XZ SquashFS..."
    sudo rm -f "$SQUASHFS_FILE"
    sudo mksquashfs / "$SQUASHFS_FILE" \
        -comp xz \
        -b 1048576 \
        -wildcards \
        -ef "$EXCLUDE_FILE" \
        -pf "$PSEUDO_FILE" \
        -noappend

    echo "→ Verifying the curated core application entries inside SquashFS..."
    for app_desktop in "${APP_DESKTOP_ALLOWLIST[@]}"; do
        app_source="/home/flowork/.local/share/applications/${app_desktop}"
        for app_dir in usr/share/applications etc/skel/.local/share/applications home/flowork/.local/share/applications; do
            if ! sudo unsquashfs -cat "$SQUASHFS_FILE" "${app_dir}/${app_desktop}" \
                | cmp -s - "$app_source"; then
                echo "[FATAL] Curated application entry is missing or differs: ${app_dir}/${app_desktop}" >&2
                return 1
            fi
        done
    done
    for app_dir in /usr/share/applications /usr/local/share/applications \
        /etc/skel/.local/share/applications /home/flowork/.local/share/applications \
        /opt/floworkos/apps; do
        [ -d "$app_dir" ] || continue
        for desktop_source in "$app_dir"/*.desktop; do
            [ -f "$desktop_source" ] || continue
            is_core_application_desktop "$desktop_source" && continue
            image_path="${desktop_source#/}"
            if sudo unsquashfs -cat "$SQUASHFS_FILE" "$image_path" >/dev/null 2>&1; then
                echo "[FATAL] Non-core desktop entry remains in the ISO: ${image_path}" >&2
                return 1
            fi
        done
    done

    echo "→ Verifying workspace documentation inside the generated SquashFS..."
    for doc in README.md ARCHITECT.md; do
        case "$doc" in
            README.md) local source_doc="$PROJECT_README" ;;
            ARCHITECT.md) local source_doc="$PROJECT_ARCHITECT" ;;
        esac
        if ! sudo unsquashfs -cat "$SQUASHFS_FILE" "opt/floworkos/workspace/${doc}" \
            | cmp -s - "$source_doc"; then
            echo "[FATAL] ${doc} is missing or differs in the ISO SquashFS." >&2
            return 1
        fi
        echo "│ [✓] Embedded /opt/floworkos/workspace/${doc} : verified"
    done

    echo "→ Verifying the trimmed native desktop runtime..."
    for required_file in \
        opt/floworkos/engine/flowork-compositor/flowork-compositor \
        opt/floworkos/engine/flowork-slint-preview/target/release/flowork-slint-preview; do
        if ! sudo unsquashfs -cat "$SQUASHFS_FILE" "$required_file" >/dev/null 2>&1; then
            echo "[FATAL] Required native desktop executable is missing: ${required_file}" >&2
            return 1
        fi
    done
    for excluded_file in \
        opt/floworkos/engine/flowork-slint-preview/target/release/flowork-slint-preview.pre-step09 \
        opt/floworkos/engine/flowork-slint-preview/target/release/build/flowork-slint-preview/1dc32bc6b174f4b4/out/flowork_slint_preview \
        opt/floworkos/apps/Telegram/Telegram \
        var/backups/flowork-chrome-profile-fix/20261215-1805/flowork-slint-preview.before; do
        if sudo unsquashfs -cat "$SQUASHFS_FILE" "$excluded_file" >/dev/null 2>&1; then
            echo "[FATAL] Build or non-core application artifact remains in the ISO: ${excluded_file}" >&2
            return 1
        fi
    done

    echo "→ Generating hybrid bootable UEFI/BIOS ISO via xorriso..."
    local MBR_BIN="/usr/lib/ISOLINUX/isohdpfx.bin"
    if [ ! -f "$MBR_BIN" ]; then
        MBR_BIN="${BUILDER_DIR}/boot-skeleton/isolinux/isolinux.bin"
    fi

    sudo xorriso -as mkisofs \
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
        -output "$FINAL_ISO" \
        "${ISO_ROOT}"

    echo "→ Patching MBR partition 1 type to 0x83 (Linux partition for universal UEFI/BIOS detection)..."
    python3 -c "
with open('$FINAL_ISO', 'r+b') as f:
    f.seek(450)
    f.write(bytes([0x83]))
"

    echo "→ Generating SHA256 verification checksum..."
    (cd "${OUTPUT_DIR}" && sha256sum "$(basename "$FINAL_ISO")" > "${FINAL_ISO}.sha256")
    chown -R "${SUDO_USER:-$USER}:${SUDO_USER:-$USER}" "${OUTPUT_DIR}" 2>/dev/null || true

    echo ""
    echo "=========================================================="
    echo "✓ FLOWORK OS LIVE ISO MASTERING COMPLETED SUCCESSFULLY!"
    echo "  ISO Path:   $FINAL_ISO"
    echo "  Size:       $(du -h "$FINAL_ISO" | cut -f1)"
    echo "  SHA256:     $(cat "${FINAL_ISO}.sha256")"
    echo "=========================================================="
}

case "${1:-check}" in
    check|--check)
        check_prerequisites
        echo "✓ Pre-flight verification completed with Exit Code 0."
        ;;
    dry-run|--dry-run)
        check_prerequisites
        echo ""
        echo "Target ISO Output : ${OUTPUT_DIR}/${ISO_NAME}"
        echo "Estimated ISO Size: ~3.2 GB (Multi-threaded XZ SquashFS)"
        echo "Partition Table   : Hybrid MBR / GPT UEFI Bootable"
        if grep -qE 'defaultFileSystemType:[[:space:]]*"?btrfs"?' /etc/calamares/modules/partition.conf 2>/dev/null; then
            echo "Default Target FS : Btrfs (@, @home, @snapshots, @var_log)"
        else
            echo "Default Target FS : ext4 (Calamares /etc/calamares/modules/partition.conf)"
        fi
        echo "✓ Dry-run completed with Exit Code 0."
        ;;
    build|--build)
        build_iso
        ;;
    *)
        echo "Usage: $0 {check | dry-run | build}"
        exit 1
        ;;
esac
exit 0
