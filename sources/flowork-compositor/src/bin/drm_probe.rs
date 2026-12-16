use std::{
    error::Error,
    ffi::OsStr,
    io::{self, IsTerminal},
};

use smithay::backend::{
    session::{libseat::LibSeatSession, Session},
    udev::all_gpus,
};
use smithay::reexports::rustix::fs::OFlags;
use tracing::info;

const TEST_TTYS: [&str; 2] = ["tty1", "tty3"];

fn is_expected_active_vt(terminal_name: &str, active_terminal: &str) -> bool {
    TEST_TTYS.contains(&terminal_name) && active_terminal.trim() == terminal_name
}

fn require_active_vt() -> Result<(), Box<dyn Error>> {
    if !io::stdin().is_terminal() {
        return Err("DRM preflight must be run directly from /dev/tty1 or /dev/tty3.".into());
    }

    let terminal = std::fs::read_link("/proc/self/fd/0")?;
    let terminal_name = terminal
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|name| {
            name.strip_prefix("tty").is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
            })
        })
        .ok_or("stdin is not attached directly to a numbered virtual terminal.")?;
    let active_terminal = std::fs::read_to_string("/sys/class/tty/tty0/active")?;

    if !is_expected_active_vt(terminal_name, &active_terminal) {
        return Err(format!(
            "The probe only runs on active tty1 or tty3; current terminal is {terminal_name} and active terminal is {}.",
            active_terminal.trim()
        )
        .into());
    }

    Ok(())
}

fn run() -> Result<(), Box<dyn Error>> {
    require_active_vt()?;

    let (mut session, _notifier) = LibSeatSession::new()?;
    if !session.is_active() {
        return Err(
            "The libseat session is not active; switch to the dedicated test TTY first.".into(),
        );
    }

    let seat = session.seat();
    let devices = all_gpus(&seat)?;
    if devices.is_empty() {
        return Err(format!("No DRM card devices were found on {seat}.").into());
    }

    info!(
        "Active virtual terminal and libseat session confirmed on {seat}; found {} DRM card device(s).",
        devices.len()
    );

    for path in devices {
        info!("Checking libseat access to {}", path.display());
        let fd = session.open(&path, OFlags::RDWR).map_err(|error| {
            io::Error::other(format!(
                "Could not open {} through libseat: {error}",
                path.display()
            ))
        })?;
        info!("Opened DRM device node through libseat: {}", path.display());
        session.close(fd).map_err(|error| {
            io::Error::other(format!(
                "Could not close {} through libseat: {error}",
                path.display()
            ))
        })?;
    }

    info!("Preflight complete. No DRM modesetting, connector scan, or rendering was attempted.");
    Ok(())
}

fn main() {
    tracing_subscriber::fmt().with_target(false).init();

    if let Err(error) = run() {
        eprintln!("DRM preflight failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::is_expected_active_vt;

    #[test]
    fn only_allows_the_active_test_ttys() {
        assert!(is_expected_active_vt("tty3", "tty3\n"));
        assert!(is_expected_active_vt("tty1", "tty1\n"));
        assert!(!is_expected_active_vt("tty2", "tty2\n"));
        assert!(!is_expected_active_vt("tty3", "tty1\n"));
    }
}
