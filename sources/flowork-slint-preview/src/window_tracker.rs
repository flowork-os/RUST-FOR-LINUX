use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    time::Duration,
};

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningWindow {
    pub id: String,
    pub title: String,
    pub focused: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub switcher_active: bool,
    pub switcher_selected: bool,
}

pub fn list_running_windows() -> Result<Vec<RunningWindow>, String> {
    parse_compositor_window_response(compositor_ipc_request("list", None)?)
}

pub fn focus_running_window(id: &str) -> Result<(), String> {
    validate_window_id(id)?;
    compositor_ipc_request("focus", Some(id)).map(|_| ())
}

pub fn minimize_running_window(id: &str) -> Result<(), String> {
    validate_window_id(id)?;
    compositor_ipc_request("minimize", Some(id)).map(|_| ())
}

pub fn toggle_running_window_maximize(id: &str) -> Result<(), String> {
    validate_window_id(id)?;
    compositor_ipc_request("toggle-maximize", Some(id)).map(|_| ())
}

pub fn toggle_running_window_fullscreen(id: &str) -> Result<(), String> {
    validate_window_id(id)?;
    compositor_ipc_request("toggle-fullscreen", Some(id)).map(|_| ())
}

pub fn close_running_window(id: &str) -> Result<(), String> {
    validate_window_id(id)?;
    compositor_ipc_request("close", Some(id)).map(|_| ())
}

pub fn set_header_menu_open(open: bool) -> Result<(), String> {
    compositor_ipc_request("header-menu", Some(if open { "open" } else { "closed" })).map(|_| ())
}

pub fn display_title(title: &str) -> String {
    let mut chars = title.chars();
    let mut display = chars.by_ref().take(10).collect::<String>();
    if chars.next().is_some() {
        display.pop();
        display.push('…');
    }
    display
}

fn validate_window_id(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("Invalid compositor window id.".to_string());
    }
    parse_window_id(id)?;
    Ok(())
}

fn parse_window_id(id: &str) -> Result<u64, String> {
    id.parse::<u64>()
        .map_err(|_| "Invalid compositor window id.".to_string())
}

fn require_compositor_ipc_socket(path: Option<OsString>) -> Result<OsString, String> {
    path.ok_or_else(|| {
        "Flowork compositor IPC socket is not configured; this operation requires Smithay."
            .to_string()
    })
}

fn compositor_ipc_request(action: &str, id: Option<&str>) -> Result<Value, String> {
    let path = require_compositor_ipc_socket(std::env::var_os("FLOWORK_NESTED_IPC_SOCKET"))?;
    let mut stream = UnixStream::connect(path)
        .map_err(|error| format!("Could not connect to Flowork compositor IPC: {}", error))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| format!("Could not configure Flowork compositor IPC: {}", error))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| format!("Could not configure Flowork compositor IPC: {}", error))?;

    let request = match id {
        Some(id) => format!("{action}\t{id}\n"),
        None => format!("{action}\n"),
    };
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("Could not send Flowork compositor IPC request: {}", error))?;

    let mut response = String::new();
    BufReader::new(stream)
        .take(1024 * 1024)
        .read_line(&mut response)
        .map_err(|error| format!("Could not read Flowork compositor IPC response: {}", error))?;
    let response: Value = serde_json::from_str(&response)
        .map_err(|error| format!("Invalid Flowork compositor IPC response: {}", error))?;
    if response.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Flowork compositor IPC request failed.")
            .to_string());
    }
    Ok(response)
}

fn parse_compositor_window_response(response: Value) -> Result<Vec<RunningWindow>, String> {
    let windows = response
        .get("windows")
        .and_then(Value::as_array)
        .ok_or_else(|| "Flowork compositor window data must be an array.".to_string())?;
    parse_running_windows(&Value::Array(windows.clone()).to_string())
}

fn parse_running_windows(raw: &str) -> Result<Vec<RunningWindow>, String> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|error| format!("Invalid compositor window data: {}", error))?;
    let windows = value
        .as_array()
        .ok_or_else(|| "Compositor window data must be a JSON array.".to_string())?;

    Ok(windows
        .iter()
        .filter_map(|window| {
            let app_id = window.get("app_id")?.as_str()?.trim();
            if app_id.is_empty() {
                return None;
            }

            let title = window
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .unwrap_or(app_id);
            let id = window.get("id")?.as_u64()?.to_string();

            Some(RunningWindow {
                id,
                title: title.to_string(),
                focused: window
                    .get("is_focused")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                minimized: window
                    .get("is_minimized")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                maximized: window
                    .get("is_maximized")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                fullscreen: window
                    .get("is_fullscreen")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                switcher_active: window
                    .get("is_switcher_active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                switcher_selected: window
                    .get("is_switcher_selected")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_external_windows_and_omits_the_slint_desktop_surface() {
        let windows = parse_running_windows(
            r#"[
                {"id": 1, "title": "Flowork Desktop Preview", "app_id": null, "is_focused": false},
                {"id": 7, "title": "Editor", "app_id": "code", "is_focused": true},
                {"id": 8, "title": "", "app_id": "Alacritty", "is_focused": false}
            ]"#,
        )
        .unwrap();

        assert_eq!(
            windows,
            vec![
                RunningWindow {
                    id: "7".to_string(),
                    title: "Editor".to_string(),
                    focused: true,
                    minimized: false,
                    maximized: false,
                    fullscreen: false,
                    switcher_active: false,
                    switcher_selected: false,
                },
                RunningWindow {
                    id: "8".to_string(),
                    title: "Alacritty".to_string(),
                    focused: false,
                    minimized: false,
                    maximized: false,
                    fullscreen: false,
                    switcher_active: false,
                    switcher_selected: false,
                },
            ]
        );
    }

    #[test]
    fn rejects_invalid_window_data() {
        assert!(parse_running_windows("not json").is_err());
        assert!(parse_running_windows("{}").is_err());
    }

    #[test]
    fn refuses_non_numeric_window_ids() {
        assert!(validate_window_id("1; id").is_err());
        assert!(validate_window_id("12").is_ok());
    }

    #[test]
    fn requires_smithay_ipc_instead_of_falling_back_to_x11() {
        assert_eq!(
            require_compositor_ipc_socket(None).unwrap_err(),
            "Flowork compositor IPC socket is not configured; this operation requires Smithay."
        );
    }

    #[test]
    fn limits_running_app_titles_to_ten_characters() {
        assert_eq!(display_title("Firefox"), "Firefox");
        assert_eq!(display_title("Visual Studio Code"), "Visual St…");
        assert_eq!(
            display_title("🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥🔥"),
            "🔥🔥🔥🔥🔥🔥🔥🔥🔥…"
        );
    }

    #[test]
    fn parses_flowork_compositor_window_list() {
        let windows = parse_compositor_window_response(serde_json::json!({
            "ok": true,
            "windows": [{
                "id": 7,
                "title": "Editor",
                "app_id": "code",
                "is_focused": true,
                "is_minimized": true,
                "is_maximized": false,
                "is_fullscreen": true,
                "is_switcher_active": true,
                "is_switcher_selected": true
            }]
        }))
        .unwrap();

        assert_eq!(
            windows,
            vec![RunningWindow {
                id: "7".to_string(),
                title: "Editor".to_string(),
                focused: true,
                minimized: true,
                maximized: false,
                fullscreen: true,
                switcher_active: true,
                switcher_selected: true,
            }]
        );
    }

    #[test]
    fn older_window_responses_default_to_normal_state() {
        let windows = parse_running_windows(
            r#"[{"id":7,"app_id":"code","title":"project","is_focused":true}]"#,
        )
        .unwrap();
        assert_eq!(
            windows[0],
            RunningWindow {
                id: "7".to_string(),
                title: "project".to_string(),
                focused: true,
                minimized: false,
                maximized: false,
                fullscreen: false,
                switcher_active: false,
                switcher_selected: false,
            }
        );
    }

    #[test]
    fn rejects_invalid_flowork_compositor_window_list() {
        assert!(parse_compositor_window_response(serde_json::json!({
            "ok": true,
            "windows": {}
        }))
        .is_err());
    }
}
