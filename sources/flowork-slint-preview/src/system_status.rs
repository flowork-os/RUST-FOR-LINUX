use chrono::Local;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use crate::services::brightness::read_brightness;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeStatus {
    pub percent: i32,
    pub label: String,
    pub muted: bool,
    pub is_placeholder: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostStatusSnapshot {
    pub clock_text: String,
    pub wifi_label: String,
    pub wifi_connected: bool,
    pub wifi_enabled: bool,
    pub wifi_radio_available: bool,
    pub wifi_control_error: String,
    pub wifi_is_placeholder: bool,
    pub volume_percent: i32,
    pub volume_label: String,
    pub volume_muted: bool,
    pub volume_is_placeholder: bool,
    pub battery_percent: i32,
    pub battery_label: String,
    pub battery_is_placeholder: bool,
    pub brightness_percent: i32,
    pub brightness_label: String,
    pub brightness_available: bool,
    pub brightness_device: String,
    pub brightness_maximum: u32,
    pub brightness_control_error: String,
}

/// Collects real system status where available via Linux sysfs and local clock,
/// and explicitly flags any value that still uses a placeholder backend.
pub fn read_system_status() -> HostStatusSnapshot {
    let clock_text = Local::now().format("%H:%M").to_string();
    let (wifi_connected, wifi_label, wifi_is_placeholder) = read_internet_status();
    let (wifi_enabled, wifi_radio_available, wifi_control_error) = match read_wifi_radio_enabled() {
        Ok(enabled) => (enabled, true, String::new()),
        Err(error) => (false, false, error),
    };
    let volume = read_volume_status();

    let (battery_percent, battery_label, battery_is_placeholder) = match read_battery_sysfs() {
        Ok(Some(status)) => status,
        Ok(None) => (0, "Battery unavailable".to_string(), true),
        Err(error) => {
            eprintln!("[Flowork services] Could not read battery status: {error}");
            (0, "Battery unavailable".to_string(), true)
        }
    };
    let (
        brightness_percent,
        brightness_label,
        brightness_available,
        brightness_device,
        brightness_maximum,
        brightness_control_error,
    ) = match read_brightness() {
        Ok(Some(status)) => (
            status.percent,
            format!("{}%", status.percent),
            true,
            status.device,
            status.maximum,
            String::new(),
        ),
        Ok(None) => (
            0,
            "Brightness unavailable".to_string(),
            false,
            String::new(),
            0,
            String::new(),
        ),
        Err(error) => {
            let message = error.to_string();
            eprintln!("[Flowork services] Could not read backlight status: {message}");
            (
                0,
                "Brightness unavailable".to_string(),
                false,
                String::new(),
                0,
                message,
            )
        }
    };

    HostStatusSnapshot {
        clock_text,
        wifi_label,
        wifi_connected,
        wifi_enabled,
        wifi_radio_available,
        wifi_control_error,
        wifi_is_placeholder,
        volume_percent: volume.percent,
        volume_label: volume.label,
        volume_muted: volume.muted,
        volume_is_placeholder: volume.is_placeholder,
        battery_percent,
        battery_label,
        battery_is_placeholder,
        brightness_percent,
        brightness_label,
        brightness_available,
        brightness_device,
        brightness_maximum,
        brightness_control_error,
    }
}

pub fn read_volume_status() -> VolumeStatus {
    read_volume_status_with(OsStr::new("pactl"), OsStr::new("wpctl"))
}

fn read_volume_status_with(pactl: &OsStr, wpctl: &OsStr) -> VolumeStatus {
    match read_pactl_volume_status(pactl) {
        Ok(status) => status,
        Err(pactl_error) => match read_wpctl_volume_status(wpctl) {
            Ok(status) => status,
            Err(wpctl_error) => unavailable_volume(format!(
                "{pactl_error}; PipeWire fallback failed: {wpctl_error}"
            )),
        },
    }
}

fn read_pactl_volume_status(program: &OsStr) -> Result<VolumeStatus, String> {
    let volume_output = Command::new(program)
        .args(["get-sink-volume", "@DEFAULT_SINK@"])
        .output()
        .map_err(|error| format!("Could not run pactl: {error}"))?;
    if !volume_output.status.success() {
        return Err(command_failure("pactl get-sink-volume", &volume_output));
    }
    let Some(percent) = parse_pactl_volume(&String::from_utf8_lossy(&volume_output.stdout)) else {
        return Err("Could not parse default audio sink volume.".to_string());
    };

    let mute_output = Command::new(program)
        .args(["get-sink-mute", "@DEFAULT_SINK@"])
        .output()
        .map_err(|error| format!("Could not run pactl: {error}"))?;
    if !mute_output.status.success() {
        return Err(command_failure("pactl get-sink-mute", &mute_output));
    }
    let Some(muted) = parse_pactl_mute(&String::from_utf8_lossy(&mute_output.stdout)) else {
        return Err("Could not parse default audio sink mute state.".into());
    };

    Ok(VolumeStatus {
        percent,
        label: if muted {
            format!("{percent}% (muted)")
        } else {
            format!("{percent}%")
        },
        muted,
        is_placeholder: false,
    })
}

fn read_wpctl_volume_status(program: &OsStr) -> Result<VolumeStatus, String> {
    let output = Command::new(program)
        .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .output()
        .map_err(|error| format!("Could not run wpctl: {error}"))?;
    if !output.status.success() {
        return Err(command_failure("wpctl get-volume", &output));
    }
    let Some((percent, muted)) = parse_wpctl_volume(&String::from_utf8_lossy(&output.stdout))
    else {
        return Err("Could not parse PipeWire default sink volume.".into());
    };

    Ok(VolumeStatus {
        percent,
        label: if muted {
            format!("{percent}% (muted)")
        } else {
            format!("{percent}%")
        },
        muted,
        is_placeholder: false,
    })
}

pub fn set_system_volume(percent: i32) -> Result<(), String> {
    set_system_volume_with_backends(OsStr::new("pactl"), OsStr::new("wpctl"), percent)
}

fn set_system_volume_with(program: &OsStr, percent: i32) -> Result<(), String> {
    if !(0..=100).contains(&percent) {
        return Err("Volume must be between 0 and 100.".to_string());
    }
    run_pactl_with(
        program,
        &["set-sink-volume", "@DEFAULT_SINK@", &format!("{percent}%")],
    )
}

fn set_system_volume_with_backends(
    pactl: &OsStr,
    wpctl: &OsStr,
    percent: i32,
) -> Result<(), String> {
    if !(0..=100).contains(&percent) {
        return Err("Volume must be between 0 and 100.".to_string());
    }
    match set_system_volume_with(pactl, percent) {
        Ok(()) => Ok(()),
        Err(pactl_error) => run_wpctl_with(
            wpctl,
            &["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{percent}%")],
        )
        .map_err(|wpctl_error| format!("{pactl_error}; PipeWire fallback failed: {wpctl_error}")),
    }
}

pub fn toggle_system_mute() -> Result<(), String> {
    toggle_system_mute_with_backends(OsStr::new("pactl"), OsStr::new("wpctl"))
}

fn toggle_system_mute_with(program: &OsStr) -> Result<(), String> {
    run_pactl_with(program, &["set-sink-mute", "@DEFAULT_SINK@", "toggle"])
}

fn toggle_system_mute_with_backends(pactl: &OsStr, wpctl: &OsStr) -> Result<(), String> {
    match toggle_system_mute_with(pactl) {
        Ok(()) => Ok(()),
        Err(pactl_error) => run_wpctl_with(wpctl, &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
            .map_err(|wpctl_error| {
                format!("{pactl_error}; PipeWire fallback failed: {wpctl_error}")
            }),
    }
}

pub fn set_wifi_radio_enabled(enabled: bool) -> Result<(), String> {
    set_wifi_radio_enabled_with(OsStr::new("nmcli"), enabled)
}

fn set_wifi_radio_enabled_with(program: &OsStr, enabled: bool) -> Result<(), String> {
    run_nmcli_with(
        program,
        &["radio", "wifi", if enabled { "on" } else { "off" }],
    )
}

fn read_wifi_radio_enabled() -> Result<bool, String> {
    let output = Command::new("nmcli")
        .args(["--terse", "radio", "wifi"])
        .output()
        .map_err(|error| format!("Could not run nmcli: {error}"))?;
    if !output.status.success() {
        return Err(command_failure("nmcli radio wifi", &output));
    }

    parse_nm_wifi_radio(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "Could not parse nmcli Wi-Fi radio state.".to_string())
}

fn parse_nm_wifi_radio(raw: &str) -> Option<bool> {
    match raw.trim() {
        "enabled" => Some(true),
        "disabled" => Some(false),
        _ => None,
    }
}

fn read_internet_status() -> (bool, String, bool) {
    let output = match Command::new("nmcli")
        .args(["--terse", "networking", "connectivity", "check"])
        .output()
    {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            return (
                false,
                format!(
                    "Internet check unavailable: {}",
                    command_failure("nmcli connectivity check", &output)
                ),
                true,
            );
        }
        Err(error) => {
            return (
                false,
                format!("Internet check unavailable: could not run nmcli: {error}"),
                true,
            );
        }
    };

    parse_nm_connectivity(&String::from_utf8_lossy(&output.stdout)).unwrap_or_else(|| {
        (
            false,
            format!(
                "Internet status unknown: {}",
                String::from_utf8_lossy(&output.stdout).trim()
            ),
            true,
        )
    })
}

fn parse_nm_connectivity(raw: &str) -> Option<(bool, String, bool)> {
    match raw.trim() {
        "full" => Some((true, "Internet connected".to_string(), false)),
        "limited" => Some((false, "Connected, limited internet".to_string(), false)),
        "portal" => Some((false, "Captive portal detected".to_string(), false)),
        "none" => Some((false, "No internet connection".to_string(), false)),
        "unknown" => Some((false, "Internet status unknown".to_string(), true)),
        _ => None,
    }
}

fn parse_pactl_volume(raw: &str) -> Option<i32> {
    let values = raw
        .split_whitespace()
        .filter_map(|word| word.trim_matches(',').strip_suffix('%'))
        .filter_map(|percent| percent.parse::<i32>().ok())
        .map(|percent| percent.clamp(0, 100))
        .collect::<Vec<_>>();
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<i32>() / values.len() as i32)
}

fn parse_pactl_mute(raw: &str) -> Option<bool> {
    let value = raw.trim().strip_prefix("Mute:")?.trim();
    match value {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn parse_wpctl_volume(raw: &str) -> Option<(i32, bool)> {
    let mut fields = raw.split_whitespace();
    if fields.next()? != "Volume:" {
        return None;
    }
    let factor = fields.next()?.parse::<f64>().ok()?;
    if !factor.is_finite() || factor < 0.0 {
        return None;
    }
    let percent = (factor * 100.0).round().clamp(0.0, 100.0) as i32;
    let muted = fields.any(|field| field == "[MUTED]");
    Some((percent, muted))
}

fn unavailable_volume(message: String) -> VolumeStatus {
    VolumeStatus {
        percent: 0,
        label: format!("Unavailable ({message})"),
        muted: false,
        is_placeholder: true,
    }
}

fn run_pactl_with(program: &OsStr, args: &[&str]) -> Result<(), String> {
    run_system_command(program, args, "pactl")
}

fn run_wpctl_with(program: &OsStr, args: &[&str]) -> Result<(), String> {
    run_system_command(program, args, "wpctl")
}

fn run_nmcli_with(program: &OsStr, args: &[&str]) -> Result<(), String> {
    run_system_command(program, args, "nmcli")
}

fn run_system_command(program: &OsStr, args: &[&str], command: &str) -> Result<(), String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("Could not run {command}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(command_failure(command, &output))
    }
}

fn command_failure(command: &str, output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.is_empty() {
        format!("{command} exited with {}", output.status)
    } else {
        format!("{command}: {stderr}")
    }
}

#[derive(Debug)]
struct BatteryReading {
    capacity_percent: i32,
    state: String,
    energy_now_uwh: Option<u64>,
    energy_full_uwh: Option<u64>,
    power_now_uw: Option<u64>,
}

fn read_battery_sysfs() -> std::io::Result<Option<(i32, String, bool)>> {
    read_battery_sysfs_from(Path::new("/sys/class/power_supply"))
}

fn read_battery_sysfs_from(root: &Path) -> std::io::Result<Option<(i32, String, bool)>> {
    let mut entries = fs::read_dir(root)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());

    let mut batteries = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("BAT") {
            continue;
        }
        let directory = entry.path();
        if fs::read_to_string(directory.join("type"))
            .ok()
            .is_some_and(|kind| kind.trim() != "Battery")
        {
            continue;
        }

        let energy_now_uwh = read_positive_counter(&directory.join("energy_now"));
        let energy_full_uwh = read_positive_counter(&directory.join("energy_full"));
        let capacity_percent = fs::read_to_string(directory.join("capacity"))
            .ok()
            .and_then(|raw| parse_percent_clamped(&raw))
            .or_else(|| Some(percent_from_energy(energy_now_uwh?, energy_full_uwh?)));
        let Some(capacity_percent) = capacity_percent else {
            eprintln!(
                "[Flowork services] Skipping battery {} with no valid capacity data",
                directory.display()
            );
            continue;
        };
        let state = fs::read_to_string(directory.join("status"))
            .map(|raw| normalize_battery_state(&raw))
            .unwrap_or_else(|_| "Unknown".to_string());

        batteries.push(BatteryReading {
            capacity_percent,
            state,
            energy_now_uwh,
            energy_full_uwh,
            power_now_uw: read_positive_counter(&directory.join("power_now")),
        });
    }

    if batteries.is_empty() {
        return Ok(None);
    }

    let percent = aggregate_battery_percentage(&batteries);
    let state = aggregate_battery_state(&batteries);
    let remaining_minutes = estimate_battery_minutes(&batteries, &state);
    let state_label = match remaining_minutes {
        Some(minutes) if state == "Discharging" => {
            format!("{state} · {} remaining", format_battery_duration(minutes))
        }
        Some(minutes) if state == "Charging" => {
            format!("{state} · {} to full", format_battery_duration(minutes))
        }
        _ => state,
    };
    Ok(Some((
        percent,
        format!("{percent}% ({state_label})"),
        false,
    )))
}

fn read_positive_counter(path: &Path) -> Option<u64> {
    fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|value| *value > 0)
}

fn normalize_battery_state(raw: &str) -> String {
    match raw.trim() {
        "Charging" => "Charging",
        "Discharging" => "Discharging",
        "Full" => "Full",
        "Not charging" => "Not charging",
        _ => "Unknown",
    }
    .to_string()
}

fn percent_from_energy(energy_now_uwh: u64, energy_full_uwh: u64) -> i32 {
    (((energy_now_uwh as u128 * 100) + (energy_full_uwh as u128 / 2)) / energy_full_uwh as u128)
        .min(100) as i32
}

fn aggregate_battery_percentage(batteries: &[BatteryReading]) -> i32 {
    let has_energy_data = batteries
        .iter()
        .all(|battery| battery.energy_now_uwh.is_some() && battery.energy_full_uwh.is_some());
    if has_energy_data {
        let energy_now = batteries.iter().fold(0_u128, |total, battery| {
            total.saturating_add(battery.energy_now_uwh.unwrap_or_default() as u128)
        });
        let energy_full = batteries.iter().fold(0_u128, |total, battery| {
            total.saturating_add(battery.energy_full_uwh.unwrap_or_default() as u128)
        });
        if energy_full > 0 {
            return (((energy_now * 100) + energy_full / 2) / energy_full).min(100) as i32;
        }
    }

    (batteries
        .iter()
        .map(|battery| battery.capacity_percent as i64)
        .sum::<i64>()
        / batteries.len() as i64) as i32
}

fn aggregate_battery_state(batteries: &[BatteryReading]) -> String {
    let first_state = &batteries[0].state;
    if batteries
        .iter()
        .all(|battery| battery.state == *first_state)
    {
        first_state.clone()
    } else {
        "Mixed".to_string()
    }
}

fn estimate_battery_minutes(batteries: &[BatteryReading], state: &str) -> Option<u128> {
    if !matches!(state, "Charging" | "Discharging")
        || !batteries.iter().all(|battery| {
            battery.energy_now_uwh.is_some()
                && battery.energy_full_uwh.is_some()
                && battery.power_now_uw.is_some()
        })
    {
        return None;
    }

    let energy_delta = batteries.iter().fold(0_u128, |total, battery| {
        let now = battery.energy_now_uwh.unwrap_or_default() as u128;
        let full = battery.energy_full_uwh.unwrap_or_default() as u128;
        let delta = if state == "Charging" {
            full.saturating_sub(now)
        } else {
            now
        };
        total.saturating_add(delta)
    });
    let power = batteries.iter().fold(0_u128, |total, battery| {
        total.saturating_add(battery.power_now_uw.unwrap_or_default() as u128)
    });
    if energy_delta == 0 || power == 0 {
        return None;
    }

    Some((energy_delta.saturating_mul(60).saturating_add(power - 1)) / power)
}

fn format_battery_duration(minutes: u128) -> String {
    let hours = minutes / 60;
    let remaining_minutes = minutes % 60;
    if hours == 0 {
        format!("{remaining_minutes}m")
    } else if remaining_minutes == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h {remaining_minutes}m")
    }
}

pub fn parse_percent_clamped(raw: &str) -> Option<i32> {
    let parsed: i32 = raw.trim().parse().ok()?;
    Some(parsed.clamp(0, 100))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct CommandFixture {
        root: std::path::PathBuf,
        program: std::path::PathBuf,
        arguments: std::path::PathBuf,
    }

    impl CommandFixture {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};

            static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);
            let root = loop {
                let unique = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system clock should be after Unix epoch")
                    .as_nanos();
                let sequence = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
                let root = std::env::temp_dir().join(format!(
                    "flowork-system-command-{}-{unique}-{sequence}",
                    std::process::id()
                ));
                match fs::create_dir(&root) {
                    Ok(()) => break root,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("create command fixture: {error}"),
                }
            };
            let program = root.join("command");
            let arguments = root.join("arguments");
            fs::write(
                &program,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
                    arguments.display()
                ),
            )
            .expect("write command fixture");
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700))
                .expect("make command fixture executable");
            Self {
                root,
                program,
                arguments,
            }
        }

        fn recorded_arguments(&self) -> Vec<String> {
            fs::read_to_string(&self.arguments)
                .expect("read command arguments")
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn set_script(&self, script: &str) {
            fs::write(&self.program, script).expect("replace command fixture script");
        }
    }

    impl Drop for CommandFixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).expect("remove command fixture");
        }
    }

    struct BatteryFixture {
        root: std::path::PathBuf,
    }

    impl BatteryFixture {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock should be after Unix epoch")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "flowork-battery-status-{}-{unique}",
                std::process::id()
            ));
            fs::create_dir_all(&root).expect("create power supply fixture");
            Self { root }
        }

        fn device(&self, name: &str, fields: &[(&str, &str)]) {
            let directory = self.root.join(name);
            fs::create_dir_all(&directory).expect("create power supply device");
            for (field, value) in fields {
                fs::write(directory.join(field), value).expect("write power supply attribute");
            }
        }
    }

    impl Drop for BatteryFixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).expect("remove power supply fixture");
        }
    }

    #[test]
    fn clamps_battery_percentage_values() {
        assert_eq!(parse_percent_clamped("85\n"), Some(85));
        assert_eq!(parse_percent_clamped("140"), Some(100));
        assert_eq!(parse_percent_clamped("-5"), Some(0));
        assert_eq!(parse_percent_clamped("invalid"), None);
    }

    #[test]
    fn parses_full_network_connectivity() {
        assert_eq!(
            parse_nm_connectivity("full\n"),
            Some((true, "Internet connected".into(), false))
        );
    }

    #[test]
    fn parses_limited_network_connectivity() {
        assert_eq!(
            parse_nm_connectivity("limited"),
            Some((false, "Connected, limited internet".into(), false))
        );
    }

    #[test]
    fn parses_portal_network_connectivity() {
        assert_eq!(
            parse_nm_connectivity("portal"),
            Some((false, "Captive portal detected".into(), false))
        );
    }

    #[test]
    fn parses_disconnected_network_connectivity() {
        assert_eq!(
            parse_nm_connectivity("none"),
            Some((false, "No internet connection".into(), false))
        );
    }

    #[test]
    fn marks_unknown_network_connectivity_unavailable() {
        assert_eq!(
            parse_nm_connectivity("unknown"),
            Some((false, "Internet status unknown".into(), true))
        );
    }

    #[test]
    fn rejects_malformed_network_connectivity() {
        assert_eq!(parse_nm_connectivity("unexpected"), None);
    }

    #[test]
    fn parses_enabled_wifi_radio_state() {
        assert_eq!(parse_nm_wifi_radio("enabled\n"), Some(true));
    }

    #[test]
    fn parses_disabled_wifi_radio_state() {
        assert_eq!(parse_nm_wifi_radio("disabled"), Some(false));
    }

    #[test]
    fn rejects_malformed_wifi_radio_state() {
        assert_eq!(parse_nm_wifi_radio("unknown"), None);
    }

    #[test]
    fn averages_default_sink_channel_volumes() {
        assert_eq!(
            parse_pactl_volume(
                "Volume: front-left: 20316 / 31% / -30.00 dB, front-right: 21626 / 33% / -29.00 dB"
            ),
            Some(32)
        );
    }

    #[test]
    fn clamps_parsed_volume_percentages() {
        assert_eq!(parse_pactl_volume("Volume: 150%"), Some(100));
        assert_eq!(parse_pactl_volume("Volume: -5%"), Some(0));
    }

    #[test]
    fn rejects_malformed_volume_output() {
        assert_eq!(parse_pactl_volume("Volume: invalid"), None);
    }

    #[test]
    fn parses_muted_sink_state() {
        assert_eq!(parse_pactl_mute("Mute: yes\n"), Some(true));
    }

    #[test]
    fn parses_unmuted_sink_state() {
        assert_eq!(parse_pactl_mute("Mute: no"), Some(false));
    }

    #[test]
    fn rejects_malformed_mute_state() {
        assert_eq!(parse_pactl_mute("unknown"), None);
    }

    #[test]
    fn parses_wpctl_volume_and_muted_state() {
        assert_eq!(parse_wpctl_volume("Volume: 0.40\n"), Some((40, false)));
        assert_eq!(
            parse_wpctl_volume("Volume: 0.455 [MUTED]\n"),
            Some((46, true))
        );
        assert_eq!(parse_wpctl_volume("Volume: invalid"), None);
    }

    #[test]
    fn reads_pipewire_volume_when_pactl_is_unavailable() {
        let fixture = CommandFixture::new();
        fixture.set_script("#!/bin/sh\nprintf 'Volume: 0.40 [MUTED]\\n'\n");
        let missing_pactl = fixture.root.join("missing-pactl");

        assert_eq!(
            read_volume_status_with(missing_pactl.as_os_str(), fixture.program.as_os_str()),
            VolumeStatus {
                percent: 40,
                label: "40% (muted)".into(),
                muted: true,
                is_placeholder: false,
            }
        );
    }

    #[test]
    fn rejects_negative_volume_requests() {
        assert!(set_system_volume(-1).is_err());
    }

    #[test]
    fn rejects_volume_requests_above_one_hundred() {
        assert!(set_system_volume(101).is_err());
    }

    #[test]
    fn sets_volume_at_both_valid_boundaries_using_argv() {
        let fixture = CommandFixture::new();
        set_system_volume_with(fixture.program.as_os_str(), 0).expect("set zero volume");
        assert_eq!(
            fixture.recorded_arguments(),
            ["set-sink-volume", "@DEFAULT_SINK@", "0%"]
        );

        set_system_volume_with(fixture.program.as_os_str(), 100).expect("set full volume");
        assert_eq!(
            fixture.recorded_arguments(),
            ["set-sink-volume", "@DEFAULT_SINK@", "100%"]
        );
    }

    #[test]
    fn falls_back_to_wpctl_for_volume_and_mute_controls() {
        let fixture = CommandFixture::new();
        let missing_pactl = fixture.root.join("missing-pactl");

        set_system_volume_with_backends(missing_pactl.as_os_str(), fixture.program.as_os_str(), 42)
            .expect("set PipeWire volume");
        assert_eq!(
            fixture.recorded_arguments(),
            ["set-volume", "@DEFAULT_AUDIO_SINK@", "42%"]
        );

        toggle_system_mute_with_backends(missing_pactl.as_os_str(), fixture.program.as_os_str())
            .expect("toggle PipeWire mute");
        assert_eq!(
            fixture.recorded_arguments(),
            ["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]
        );
    }

    #[test]
    fn toggles_mute_using_default_sink_argv() {
        let fixture = CommandFixture::new();
        toggle_system_mute_with(fixture.program.as_os_str()).expect("toggle mute");
        assert_eq!(
            fixture.recorded_arguments(),
            ["set-sink-mute", "@DEFAULT_SINK@", "toggle"]
        );
    }

    #[test]
    fn toggles_wifi_radio_using_nmcli_argv() {
        let fixture = CommandFixture::new();
        set_wifi_radio_enabled_with(fixture.program.as_os_str(), true).expect("enable Wi-Fi");
        assert_eq!(fixture.recorded_arguments(), ["radio", "wifi", "on"]);

        set_wifi_radio_enabled_with(fixture.program.as_os_str(), false).expect("disable Wi-Fi");
        assert_eq!(fixture.recorded_arguments(), ["radio", "wifi", "off"]);
    }

    #[test]
    fn reads_single_battery_capacity_and_state() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("type", "Battery\n"),
                ("capacity", "74\n"),
                ("status", "Charging\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root).expect("read fixture"),
            Some((74, "74% (Charging)".into(), false))
        );
    }

    #[test]
    fn ignores_ac_supply_even_when_named_like_a_battery() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT-ac",
            &[
                ("type", "Mains\n"),
                ("capacity", "100\n"),
                ("status", "Full\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root).expect("read fixture"),
            None
        );
    }

    #[test]
    fn ignores_non_battery_named_power_supplies() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "AC",
            &[
                ("type", "Battery\n"),
                ("capacity", "100\n"),
                ("status", "Full\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root).expect("read fixture"),
            None
        );
    }

    #[test]
    fn averages_capacity_when_energy_counters_are_unavailable() {
        let fixture = BatteryFixture::new();
        fixture.device("BAT0", &[("capacity", "40\n"), ("status", "Discharging\n")]);
        fixture.device("BAT1", &[("capacity", "80\n"), ("status", "Discharging\n")]);
        assert_eq!(
            read_battery_sysfs_from(&fixture.root).expect("read fixture"),
            Some((60, "60% (Discharging)".into(), false))
        );
    }

    #[test]
    fn weights_multiple_batteries_by_full_energy_capacity() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "50\n"),
                ("energy_now", "500\n"),
                ("energy_full", "1000\n"),
                ("status", "Full\n"),
            ],
        );
        fixture.device(
            "BAT1",
            &[
                ("capacity", "100\n"),
                ("energy_now", "9000\n"),
                ("energy_full", "9000\n"),
                ("status", "Full\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .0,
            95
        );
    }

    #[test]
    fn clamps_aggregated_energy_percentage_to_one_hundred() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "100\n"),
                ("energy_now", "12000\n"),
                ("energy_full", "10000\n"),
                ("status", "Full\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .0,
            100
        );
    }

    #[test]
    fn battery_result_does_not_depend_on_directory_creation_order() {
        let first = BatteryFixture::new();
        first.device("BAT0", &[("capacity", "30\n"), ("status", "Discharging\n")]);
        first.device("BAT1", &[("capacity", "90\n"), ("status", "Discharging\n")]);

        let second = BatteryFixture::new();
        second.device("BAT1", &[("capacity", "90\n"), ("status", "Discharging\n")]);
        second.device("BAT0", &[("capacity", "30\n"), ("status", "Discharging\n")]);

        assert_eq!(
            read_battery_sysfs_from(&first.root).expect("read first fixture"),
            read_battery_sysfs_from(&second.root).expect("read second fixture")
        );
    }

    #[test]
    fn derives_capacity_from_energy_when_capacity_is_missing() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("energy_now", "2500\n"),
                ("energy_full", "10000\n"),
                ("status", "Discharging\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .0,
            25
        );
    }

    #[test]
    fn falls_back_to_energy_when_capacity_attribute_is_malformed() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "unknown\n"),
                ("energy_now", "750\n"),
                ("energy_full", "1000\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .0,
            75
        );
    }

    #[test]
    fn skips_invalid_battery_and_keeps_later_valid_devices() {
        let fixture = BatteryFixture::new();
        fixture.device("BAT0", &[("capacity", "bad\n")]);
        fixture.device("BAT1", &[("capacity", "63\n"), ("status", "Full\n")]);
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("valid battery")
                .0,
            63
        );
    }

    #[test]
    fn returns_no_battery_for_empty_power_supply_directory() {
        let fixture = BatteryFixture::new();
        assert_eq!(
            read_battery_sysfs_from(&fixture.root).expect("read fixture"),
            None
        );
    }

    #[test]
    fn reports_power_supply_directory_errors() {
        let missing = std::env::temp_dir().join(format!(
            "flowork-missing-power-supply-{}",
            std::process::id()
        ));
        assert!(read_battery_sysfs_from(&missing).is_err());
    }

    #[test]
    fn defaults_missing_battery_state_to_unknown() {
        let fixture = BatteryFixture::new();
        fixture.device("BAT0", &[("capacity", "50\n")]);
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "50% (Unknown)"
        );
    }

    #[test]
    fn normalizes_unrecognized_battery_states() {
        let fixture = BatteryFixture::new();
        fixture.device("BAT0", &[("capacity", "50\n"), ("status", "Calibrating\n")]);
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "50% (Unknown)"
        );
    }

    #[test]
    fn estimates_discharge_time_from_energy_and_power() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "50\n"),
                ("energy_now", "5000\n"),
                ("energy_full", "10000\n"),
                ("power_now", "5000\n"),
                ("status", "Discharging\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "50% (Discharging · 1h remaining)"
        );
    }

    #[test]
    fn estimates_time_to_full_while_charging() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "75\n"),
                ("energy_now", "7500\n"),
                ("energy_full", "10000\n"),
                ("power_now", "5000\n"),
                ("status", "Charging\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "75% (Charging · 30m to full)"
        );
    }

    #[test]
    fn combines_energy_and_power_for_multiple_battery_estimate() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "50\n"),
                ("energy_now", "5000\n"),
                ("energy_full", "10000\n"),
                ("power_now", "2500\n"),
                ("status", "Discharging\n"),
            ],
        );
        fixture.device(
            "BAT1",
            &[
                ("capacity", "50\n"),
                ("energy_now", "5000\n"),
                ("energy_full", "10000\n"),
                ("power_now", "2500\n"),
                ("status", "Discharging\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "50% (Discharging · 2h remaining)"
        );
    }

    #[test]
    fn omits_estimate_when_power_counter_is_missing() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "50\n"),
                ("energy_now", "5000\n"),
                ("energy_full", "10000\n"),
                ("status", "Discharging\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "50% (Discharging)"
        );
    }

    #[test]
    fn omits_estimate_when_power_counter_is_zero_or_malformed() {
        for power in ["0\n", "invalid\n"] {
            let fixture = BatteryFixture::new();
            fixture.device(
                "BAT0",
                &[
                    ("capacity", "50\n"),
                    ("energy_now", "5000\n"),
                    ("energy_full", "10000\n"),
                    ("power_now", power),
                    ("status", "Discharging\n"),
                ],
            );
            assert_eq!(
                read_battery_sysfs_from(&fixture.root)
                    .expect("read fixture")
                    .expect("battery status")
                    .1,
                "50% (Discharging)"
            );
        }
    }

    #[test]
    fn omits_estimate_for_full_battery_state() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "100\n"),
                ("energy_now", "10000\n"),
                ("energy_full", "10000\n"),
                ("power_now", "5000\n"),
                ("status", "Full\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "100% (Full)"
        );
    }

    #[test]
    fn reports_mixed_state_without_a_single_state_time_estimate() {
        let fixture = BatteryFixture::new();
        for (name, state) in [("BAT0", "Charging\n"), ("BAT1", "Discharging\n")] {
            fixture.device(
                name,
                &[
                    ("capacity", "50\n"),
                    ("energy_now", "5000\n"),
                    ("energy_full", "10000\n"),
                    ("power_now", "5000\n"),
                    ("status", state),
                ],
            );
        }
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "50% (Mixed)"
        );
    }

    #[test]
    fn rounds_partial_minutes_up_in_battery_estimates() {
        let fixture = BatteryFixture::new();
        fixture.device(
            "BAT0",
            &[
                ("capacity", "99\n"),
                ("energy_now", "9900\n"),
                ("energy_full", "10000\n"),
                ("power_now", "1000\n"),
                ("status", "Charging\n"),
            ],
        );
        assert_eq!(
            read_battery_sysfs_from(&fixture.root)
                .expect("read fixture")
                .expect("battery status")
                .1,
            "99% (Charging · 6m to full)"
        );
    }

    #[test]
    fn formats_battery_estimates_at_minute_hour_and_exact_hour_boundaries() {
        assert_eq!(format_battery_duration(0), "0m");
        assert_eq!(format_battery_duration(59), "59m");
        assert_eq!(format_battery_duration(60), "1h");
        assert_eq!(format_battery_duration(125), "2h 5m");
    }

    #[test]
    fn energy_percentage_is_rounded_and_never_exceeds_full() {
        assert_eq!(percent_from_energy(1, 3), 33);
        assert_eq!(percent_from_energy(2, 3), 67);
        assert_eq!(percent_from_energy(4, 3), 100);
    }

    #[test]
    fn reports_unknown_state_for_unrecognized_power_supply_status() {
        assert_eq!(normalize_battery_state("Calibrating"), "Unknown");
        assert_eq!(normalize_battery_state("Full\n"), "Full");
        assert_eq!(normalize_battery_state("Not charging"), "Not charging");
    }
}
