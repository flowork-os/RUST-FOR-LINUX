mod agent;
mod context_menu;
mod file_browser;
mod launcher;
mod services;
mod system_status;
pub mod task_manager;
mod thumbnail_cache;
mod window_tracker;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::TryStreamExt;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use slint::{
    Color, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel,
};

use crate::agent::{
    build_agent_profiles, build_tool_statuses, default_flow_presets, AgentController,
    AgentTurnRequest, MessageRole, RouterTab,
};
use crate::context_menu::{
    build_empty_area_context_menu, build_item_context_menu, build_open_with_submenu,
    build_tags_submenu, next_enabled_index, ContextMenuKind, MenuAction, MenuContextState,
};
use crate::file_browser::{
    apply_item_click, apply_right_click_selection, build_breadcrumbs, build_preview_info,
    clear_tags, compress_entries_tar_gz, config_dir, copy_path_to_clipboard,
    copy_text_to_wayland_clipboard, create_new_folder, create_symlink_for, default_places,
    duplicate_entries, extract_archive_here, home_directory, list_directory_filtered,
    load_favorites, load_tags, move_to_trash, open_terminal_in_dir, open_with_default_app,
    open_with_program, paste_entries, read_local_storage, rename_entry, run_safe_preview,
    summarize_tags, toggle_favorite, toggle_tag, ClipboardMode, ClipboardPayload, ConflictPolicy,
    FavoriteEntry, FsEntry, PasteOutcome, PendingDeleteState, PlaceEntry, SortField, StorageEntry,
    ToolCapabilities, ViewMode,
};
use crate::launcher::{
    filter_apps, launch_application, load_application_catalog, AppItem, LaunchOutcome,
};
use crate::services::{BusStatus, ServiceCommandSender, ServiceEvent, SystemServiceBridge};
use crate::system_status::{
    read_system_status, read_volume_status, set_system_volume, set_wifi_radio_enabled,
    toggle_system_mute, HostStatusSnapshot,
};
use crate::task_manager::{
    filter_and_sort_processes, force_kill_process, terminate_process, ProcessInfo, ProcessSort,
    SystemMetricsSnapshot, TaskManagerSampler,
};
use crate::thumbnail_cache::create_thumbnail;
use crate::window_tracker::{
    close_running_window, display_title, focus_running_window, list_running_windows,
    minimize_running_window, set_header_menu_open, toggle_running_window_fullscreen,
    toggle_running_window_maximize, RunningWindow,
};

slint::include_modules!();

struct LauncherState {
    catalog: Vec<AppItem>,
    filtered: Vec<AppItem>,
    query: String,
    category: String,
}

struct FileManagerState {
    config_root: PathBuf,
    caps: ToolCapabilities,
    current_dir: PathBuf,
    entries: Vec<FsEntry>,
    selected_paths: Vec<PathBuf>,
    anchor_index: Option<usize>,
    folder_search: String,
    selection_extensions: Option<&'static [&'static str]>,
    view_mode: ViewMode,
    sort_field: SortField,
    sort_asc: bool,
    show_hidden: bool,
    active_tag_filter: Option<String>,
    places: Vec<PlaceEntry>,
    storage: Vec<StorageEntry>,
    favorites: Vec<FavoriteEntry>,
    tag_map: BTreeMap<PathBuf, Vec<(String, String)>>,
    clipboard: Option<ClipboardPayload>,
    pending_delete: PendingDeleteState,
    pending_rename_target: Option<PathBuf>,
    context_menu: MenuContextState,
    directory_watcher: Option<RecommendedWatcher>,
    watched_dir: Option<PathBuf>,
    directory_changed: Arc<AtomicBool>,
    directory_watch_error: Arc<Mutex<Option<String>>>,
}

struct TaskManagerUiState {
    query: String,
    sort_by: ProcessSort,
    descending: bool,
    snapshot: Option<SystemMetricsSnapshot>,
}

enum TaskManagerCommand {
    Sample,
    EndTask(u32),
    ForceKill(u32),
}

enum TaskManagerEvent {
    Sample(Result<SystemMetricsSnapshot, String>),
    ProcessAction {
        pid: u32,
        force: bool,
        result: Result<(), String>,
    },
    WorkerFailed(String),
}

struct TaskManagerWorker {
    commands: Sender<TaskManagerCommand>,
    events: mpsc::Receiver<TaskManagerEvent>,
}

#[derive(Clone, Copy)]
struct WorkflowInputSpec {
    title: &'static str,
    filter: &'static str,
    extensions: &'static [&'static str],
    minimum_selected_files: usize,
    text_hint: &'static str,
    text_required: bool,
}

#[derive(Debug)]
enum AgentTurnEvent {
    SessionStarted {
        turn_id: String,
        session_id: String,
        engine_session_id: String,
    },
    Content {
        turn_id: String,
        session_id: String,
        full_text: String,
    },
    Presentation {
        turn_id: String,
        session_id: String,
        title: String,
        content: String,
    },
    ToolStarted {
        turn_id: String,
        session_id: String,
        tool_name: String,
    },
    ToolFinished {
        turn_id: String,
        session_id: String,
        tool_name: String,
        succeeded: bool,
    },
    Finished {
        turn_id: String,
        session_id: String,
        response: String,
    },
    Failed {
        turn_id: String,
        session_id: String,
        message: String,
    },
    VoiceFailed(String),
}

#[derive(Debug)]
enum MrFlowStreamEvent {
    SessionStarted(String),
    Content(String),
    ToolStarted(String),
    ToolFinished { name: String, succeeded: bool },
    Finished(Option<String>),
    Failed(String),
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PresentationContent {
    title: String,
    content: String,
}

fn parse_hex_color(hex: &str) -> Color {
    let trimmed = hex.trim_start_matches('#');
    if trimmed.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[0..2], 16),
            u8::from_str_radix(&trimmed[2..4], 16),
            u8::from_str_radix(&trimmed[4..6], 16),
        ) {
            return Color::from_rgb_u8(r, g, b);
        }
    }
    Color::from_rgb_u8(76, 217, 235)
}

fn mrflow_event_text(value: Option<&serde_json::Value>) -> Option<String> {
    match value? {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Array(items) => {
            let text = items
                .iter()
                .filter_map(|item| mrflow_event_text(Some(item)))
                .collect::<Vec<_>>()
                .join("\n");
            (!text.is_empty()).then_some(text)
        }
        serde_json::Value::Object(fields) => ["text", "content", "summary", "result", "message"]
            .iter()
            .find_map(|key| {
                fields
                    .get(*key)
                    .and_then(|value| mrflow_event_text(Some(value)))
            }),
        _ => None,
    }
}

fn extract_presentations(text: &str) -> (String, Vec<PresentationContent>) {
    const OPEN_TAG: &str = "<present";
    const CLOSE_TAG: &str = "</present>";

    let lower = text.to_ascii_lowercase();
    let mut visible = String::with_capacity(text.len());
    let mut presentations = Vec::new();
    let mut cursor = 0;

    while let Some(relative_start) = lower[cursor..].find(OPEN_TAG) {
        let start = cursor + relative_start;
        let tag_end = start + OPEN_TAG.len();
        let tag_end_char = text[tag_end..].chars().next();
        if !tag_end_char
            .is_some_and(|character| character.is_ascii_whitespace() || character == '>')
        {
            visible.push_str(&text[cursor..tag_end]);
            cursor = tag_end;
            continue;
        }

        let Some(relative_open_end) = text[tag_end..].find('>') else {
            visible.push_str(&text[cursor..start]);
            return (visible.trim().to_string(), presentations);
        };
        let open_end = tag_end + relative_open_end;
        let Some(relative_close) = lower[open_end + 1..].find(CLOSE_TAG) else {
            visible.push_str(&text[cursor..start]);
            return (visible.trim().to_string(), presentations);
        };
        let close_start = open_end + 1 + relative_close;
        visible.push_str(&text[cursor..start]);
        let title = parse_presentation_title(&text[start..=open_end]);
        let content = text[open_end + 1..close_start].trim().to_string();
        if !content.is_empty() {
            presentations.push(PresentationContent { title, content });
        }
        cursor = close_start + CLOSE_TAG.len();
    }

    visible.push_str(&text[cursor..]);
    (visible.trim().to_string(), presentations)
}

fn parse_presentation_title(open_tag: &str) -> String {
    let lower = open_tag.to_ascii_lowercase();
    let Some(mut cursor) = lower.find("title") else {
        return "Mr. Flow Presentation".to_string();
    };
    cursor += "title".len();
    let bytes = open_tag.as_bytes();
    while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
        cursor += 1;
    }
    if bytes.get(cursor) != Some(&b'=') {
        return "Mr. Flow Presentation".to_string();
    }
    cursor += 1;
    while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
        cursor += 1;
    }
    let Some(&quote) = bytes.get(cursor) else {
        return "Mr. Flow Presentation".to_string();
    };
    if quote != b'"' && quote != b'\'' {
        return "Mr. Flow Presentation".to_string();
    }
    cursor += 1;
    let Some(relative_end) = open_tag[cursor..].find(quote as char) else {
        return "Mr. Flow Presentation".to_string();
    };
    let title = open_tag[cursor..cursor + relative_end].trim();
    if title.is_empty() {
        "Mr. Flow Presentation".to_string()
    } else {
        title.chars().take(100).collect()
    }
}

fn parse_mrflow_stream_event(line: &str) -> MrFlowStreamEvent {
    let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
        return MrFlowStreamEvent::Ignore;
    };
    match event.get("type").and_then(serde_json::Value::as_str) {
        Some("init") => event
            .get("session_id")
            .and_then(serde_json::Value::as_str)
            .map(|session_id| MrFlowStreamEvent::SessionStarted(session_id.to_string()))
            .unwrap_or(MrFlowStreamEvent::Ignore),
        Some("content" | "message") => event
            .get("content")
            .or_else(|| event.get("text"))
            .and_then(|value| mrflow_event_text(Some(value)))
            .filter(|text| !text.is_empty())
            .map(MrFlowStreamEvent::Content)
            .unwrap_or(MrFlowStreamEvent::Ignore),
        Some("tool_use") => MrFlowStreamEvent::ToolStarted(stream_tool_name(&event)),
        Some("tool_result") => MrFlowStreamEvent::ToolFinished {
            name: stream_tool_name(&event),
            succeeded: event
                .get("is_error")
                .and_then(serde_json::Value::as_bool)
                .map(|is_error| !is_error)
                .or_else(|| {
                    event
                        .get("status")
                        .and_then(serde_json::Value::as_str)
                        .map(|status| {
                            !matches!(
                                status.to_ascii_lowercase().as_str(),
                                "error" | "failed" | "failure"
                            )
                        })
                })
                .unwrap_or(true),
        },
        Some("result" | "done") => {
            MrFlowStreamEvent::Finished(["result", "summary", "text"].iter().find_map(|key| {
                event
                    .get(*key)
                    .and_then(|value| mrflow_event_text(Some(value)))
            }))
        }
        Some("error") => MrFlowStreamEvent::Failed(
            event
                .get("message")
                .or_else(|| event.get("error"))
                .and_then(|value| mrflow_event_text(Some(value)))
                .unwrap_or_else(|| "Mr. Flow reported an unspecified error.".to_string()),
        ),
        _ => MrFlowStreamEvent::Ignore,
    }
}

fn stream_tool_name(event: &serde_json::Value) -> String {
    let name = ["tool_name", "name", "tool"]
        .iter()
        .find_map(|key| event.get(*key).and_then(serde_json::Value::as_str))
        .unwrap_or("tool");
    let normalized = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == ' ' || character == '-' {
                character
            } else if character == '_' {
                ' '
            } else {
                '\0'
            }
        })
        .filter(|character| *character != '\0')
        .take(48)
        .collect::<String>();
    let normalized = normalized.trim();
    if normalized.is_empty() {
        "tool".to_string()
    } else {
        normalized.to_string()
    }
}

fn configure_mrflow_environment(command: &mut Command) -> Result<(), String> {
    command
        .env("TERM", "xterm-256color")
        .env("HOME", home_directory());
    let mut configured_keys = BTreeSet::new();
    let config_path = Path::new("/opt/floworkos/system/mrflow.env");
    match fs::read_to_string(config_path) {
        Ok(contents) => {
            for line in contents.lines().map(str::trim) {
                let Some(export) = line.strip_prefix("export ") else {
                    continue;
                };
                let Some((key, raw_value)) = export.split_once('=') else {
                    continue;
                };
                let key = key.trim();
                if key.is_empty()
                    || !key
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                {
                    continue;
                }
                let value = raw_value
                    .trim()
                    .trim_matches(|character| character == '"' || character == '\'');
                command.env(key, value);
                configured_keys.insert(key.to_string());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Could not read Mr. Flow environment config {}: {error}",
                config_path.display()
            ));
        }
    }
    for (key, value) in [
        ("FLOWORK_CONNECTOR_URL", "http://127.0.0.1:9099"),
        ("GOOGLE_GEMINI_BASE_URL", "http://127.0.0.1:9099"),
        ("FLOWORK_API_KEY", "flowork-sovereign-token"),
        ("GEMINI_API_KEY", "flowork-sovereign-token"),
    ] {
        if !configured_keys.contains(key) && std::env::var_os(key).is_none() {
            command.env(key, value);
        }
    }
    Ok(())
}

fn run_mrflow_turn(request: AgentTurnRequest, voice_enabled: bool, events: Sender<AgentTurnEvent>) {
    let mut prompt = request.prompt.clone();
    if let Some(path) = request.attachment_path.as_ref() {
        let path_text = path.display();
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif"
        ) {
            prompt = format!(
                "[User Attached Screenshot: {}]\n\
                 Inspect the attached image at the absolute path \"{}\" using the available image/file viewing tool before answering.\n\n\
                 User instruction:\n{}",
                path.file_name()
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_default(),
                path_text,
                prompt
            );
        } else {
            prompt = format!(
                "[User Attached File: {}]\n\
                 Inspect the attached file at the absolute path \"{}\" if relevant.\n\n\
                 User instruction:\n{}",
                path.file_name()
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_default(),
                path_text,
                prompt
            );
        }
    }
    if voice_enabled {
        prompt.push_str(
            "\n\n[VOICE OUTPUT ENABLED: Give your complete answer as normal visible text so it remains available as subtitles. The desktop will speak your completed answer aloud. Do not use speech-recognition or microphone input.]",
        );
    }

    let mut command = Command::new("/usr/local/bin/mrflow");
    command
        .arg("-p")
        .arg(prompt)
        .args(["-o", "stream-json"])
        .current_dir(&request.workspace_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(engine_session_id) = request.engine_session_id.as_deref() {
        command.args(["--resume", engine_session_id]);
    }
    command
        .arg("--include-directories")
        .arg(&request.workspace_dir);
    if let Some(parent) = request
        .attachment_path
        .as_ref()
        .and_then(|path| path.parent())
    {
        command.arg("--include-directories").arg(parent);
    }
    for path in [
        home_directory().join("Pictures/Screenshots"),
        PathBuf::from("/opt/floworkos/screenshots"),
        PathBuf::from("/opt/floworkos/documents/artifacts"),
        PathBuf::from("/tmp"),
    ] {
        if path.is_dir() {
            command.arg("--include-directories").arg(path);
        }
    }
    if let Err(message) = configure_mrflow_environment(&mut command) {
        let _ = events.send(AgentTurnEvent::Failed {
            turn_id: request.id,
            session_id: request.session_id,
            message,
        });
        return;
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = events.send(AgentTurnEvent::Failed {
                turn_id: request.id,
                session_id: request.session_id,
                message: format!("Could not start Mr. Flow: {error}"),
            });
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = events.send(AgentTurnEvent::Failed {
            turn_id: request.id,
            session_id: request.session_id,
            message: "Mr. Flow did not provide a response stream.".to_string(),
        });
        return;
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = events.send(AgentTurnEvent::Failed {
            turn_id: request.id,
            session_id: request.session_id,
            message: "Could not read Mr. Flow error output.".to_string(),
        });
        return;
    };

    let voice_sender = if voice_enabled {
        let (speech_sender, speech_receiver) = mpsc::channel::<String>();
        let voice_events = events.clone();
        match thread::Builder::new()
            .name("mrflow-voice-output".to_string())
            .spawn(move || {
                let mut reset = true;
                for chunk in speech_receiver {
                    if let Err(error) = speak_agent_reply(&chunk, reset) {
                        let _ = voice_events.send(AgentTurnEvent::VoiceFailed(error));
                        break;
                    }
                    reset = false;
                }
            }) {
            Ok(_) => Some(speech_sender),
            Err(error) => {
                let _ = events.send(AgentTurnEvent::VoiceFailed(format!(
                    "Could not start voice output worker: {error}"
                )));
                None
            }
        }
    } else {
        None
    };

    let stderr_reader = thread::spawn(move || {
        let mut output = String::new();
        BufReader::new(stderr)
            .read_to_string(&mut output)
            .map(|_| output)
    });
    let mut full_text = String::new();
    let mut spoken_text = String::new();
    let mut speech_pending = String::new();
    let mut emitted_presentations = 0;
    let mut failure = None;
    let mut completed = false;
    for line in BufReader::new(stdout).lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                failure = Some(format!("Could not read Mr. Flow response: {error}"));
                break;
            }
        };
        match parse_mrflow_stream_event(&line) {
            MrFlowStreamEvent::SessionStarted(engine_session_id) => {
                let _ = events.send(AgentTurnEvent::SessionStarted {
                    turn_id: request.id.clone(),
                    session_id: request.session_id.clone(),
                    engine_session_id,
                });
            }
            MrFlowStreamEvent::Content(text) => {
                full_text.push_str(&text);
                let (visible_text, presentations) = extract_presentations(&full_text);
                if let Some(delta) = visible_text.strip_prefix(&spoken_text) {
                    speech_pending.push_str(delta);
                    spoken_text.push_str(delta);
                    if let Some(sender) = voice_sender.as_ref() {
                        for chunk in take_ready_speech_chunks(&mut speech_pending, false) {
                            let _ = sender.send(chunk);
                        }
                    }
                }
                let _ = events.send(AgentTurnEvent::Content {
                    turn_id: request.id.clone(),
                    session_id: request.session_id.clone(),
                    full_text: visible_text,
                });
                for presentation in presentations.iter().skip(emitted_presentations) {
                    let _ = events.send(AgentTurnEvent::Presentation {
                        turn_id: request.id.clone(),
                        session_id: request.session_id.clone(),
                        title: presentation.title.clone(),
                        content: presentation.content.clone(),
                    });
                }
                emitted_presentations = presentations.len();
            }
            MrFlowStreamEvent::ToolStarted(tool_name) => {
                let _ = events.send(AgentTurnEvent::ToolStarted {
                    turn_id: request.id.clone(),
                    session_id: request.session_id.clone(),
                    tool_name,
                });
            }
            MrFlowStreamEvent::ToolFinished { name, succeeded } => {
                let _ = events.send(AgentTurnEvent::ToolFinished {
                    turn_id: request.id.clone(),
                    session_id: request.session_id.clone(),
                    tool_name: name,
                    succeeded,
                });
            }
            MrFlowStreamEvent::Finished(result) => {
                if full_text.is_empty() {
                    if let Some(result) = result.filter(|result| !result.is_empty()) {
                        full_text = result;
                    }
                }
                let (visible_text, presentations) = extract_presentations(&full_text);
                let _ = events.send(AgentTurnEvent::Content {
                    turn_id: request.id.clone(),
                    session_id: request.session_id.clone(),
                    full_text: visible_text,
                });
                for presentation in presentations.iter().skip(emitted_presentations) {
                    let _ = events.send(AgentTurnEvent::Presentation {
                        turn_id: request.id.clone(),
                        session_id: request.session_id.clone(),
                        title: presentation.title.clone(),
                        content: presentation.content.clone(),
                    });
                }
                completed = true;
                break;
            }
            MrFlowStreamEvent::Failed(message) => {
                failure = Some(message);
                break;
            }
            MrFlowStreamEvent::Ignore => {}
        }
    }

    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            let _ = events.send(AgentTurnEvent::Failed {
                turn_id: request.id,
                session_id: request.session_id,
                message: format!("Could not finish Mr. Flow process: {error}"),
            });
            return;
        }
    };
    let stderr = stderr_reader
        .join()
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    if let Some(message) = failure {
        let detail = stderr.trim();
        let message = if detail.is_empty() {
            message
        } else {
            format!("{message}\n{detail}")
        };
        let _ = events.send(AgentTurnEvent::Failed {
            turn_id: request.id,
            session_id: request.session_id,
            message,
        });
    } else if !status.success() {
        let detail = stderr.trim();
        let message = if detail.is_empty() {
            format!("Mr. Flow exited with {status}.")
        } else {
            format!("Mr. Flow failed: {detail}")
        };
        let _ = events.send(AgentTurnEvent::Failed {
            turn_id: request.id,
            session_id: request.session_id,
            message,
        });
    } else if !completed || full_text.trim().is_empty() {
        let detail = stderr.trim();
        let message = if detail.is_empty() {
            "Mr. Flow completed without returning an answer.".to_string()
        } else {
            format!("Mr. Flow returned no answer: {detail}")
        };
        let _ = events.send(AgentTurnEvent::Failed {
            turn_id: request.id,
            session_id: request.session_id,
            message,
        });
    } else {
        let (response, _) = extract_presentations(&full_text);
        if let Some(sender) = voice_sender.as_ref() {
            if let Some(delta) = response.strip_prefix(&spoken_text) {
                speech_pending.push_str(delta);
            } else {
                speech_pending = response.clone();
            }
            for chunk in take_ready_speech_chunks(&mut speech_pending, true) {
                let _ = sender.send(chunk);
            }
        }
        let _ = events.send(AgentTurnEvent::Finished {
            turn_id: request.id,
            session_id: request.session_id,
            response,
        });
    }
}

fn take_ready_speech_chunks(pending: &mut String, flush: bool) -> Vec<String> {
    let mut chunks = Vec::new();
    loop {
        let mut boundary = None;
        let mut previous_was_space = true;
        for (index, character) in pending.char_indices() {
            let sentence_end = matches!(character, '.' | '!' | '?' | '\n' | '。' | '！' | '？');
            let next_is_space = pending[index + character.len_utf8()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace);
            if sentence_end && (next_is_space || character == '\n') {
                boundary = Some(index + character.len_utf8());
                break;
            }
            if index >= 220 && previous_was_space {
                boundary = Some(index);
                break;
            }
            previous_was_space = character.is_whitespace();
        }
        let Some(end) = boundary.or_else(|| flush.then_some(pending.len())) else {
            break;
        };
        let chunk = pending[..end].trim().to_string();
        pending.drain(..end);
        if !chunk.is_empty() {
            chunks.push(chunk);
        }
        if pending.is_empty() {
            break;
        }
    }
    chunks
}

fn start_agent_turn(
    agent: &mut AgentController,
    prompt: &str,
    workspace_dir: &Path,
    voice_enabled: bool,
    events: Sender<AgentTurnEvent>,
) -> Result<(), String> {
    let request = agent.begin_prompt(prompt, workspace_dir)?;
    let turn_id = request.id.clone();
    let session_id = request.session_id.clone();
    if let Err(error) = thread::Builder::new()
        .name("mrflow-agent-turn".to_string())
        .spawn(move || run_mrflow_turn(request, voice_enabled, events))
    {
        let message = format!("Could not start Mr. Flow worker: {error}");
        agent.fail_turn(&turn_id, &session_id, message.clone());
        return Err(message);
    }
    Ok(())
}

fn capture_agent_screenshot() -> Result<PathBuf, String> {
    if let Some(ipc_socket) = std::env::var_os("FLOWORK_NESTED_IPC_SOCKET") {
        return capture_smithay_nested_screenshot(Path::new(&ipc_socket));
    }

    validate_wayland_screenshot_session(std::env::var_os("WAYLAND_DISPLAY").as_deref())
        .map_err(str::to_string)?;

    let screenshots_dir = home_directory().join("Pictures/Screenshots");
    fs::create_dir_all(&screenshots_dir)
        .map_err(|error| format!("Could not create screenshot directory: {error}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("System clock is before Unix epoch: {error}"))?
        .as_millis();
    let output_path = screenshots_dir.join(format!("MrFlow-{stamp}.png"));

    match capture_grim_screenshot(&output_path) {
        Ok(path) => Ok(path),
        Err(grim_error) => capture_portal_screenshot(&output_path).map_err(|portal_error| {
            format!("{grim_error}; screenshot portal fallback failed: {portal_error}")
        }),
    }
}

fn capture_grim_screenshot(output_path: &Path) -> Result<PathBuf, String> {
    let output = Command::new("grim")
        .arg(&output_path)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Could not start Wayland screenshot capture (grim): {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("Wayland screenshot capture failed with {}.", output.status)
        } else {
            format!("Wayland screenshot capture failed: {detail}")
        });
    }
    if !output_path.is_file() {
        return Err(format!(
            "Screenshot tool completed without creating {}.",
            output_path.display()
        ));
    }
    Ok(output_path.to_path_buf())
}

fn capture_portal_screenshot(output_path: &Path) -> Result<PathBuf, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Could not start screenshot portal runtime: {error}"))?;
    runtime.block_on(capture_portal_screenshot_async(output_path))
}

async fn capture_portal_screenshot_async(output_path: &Path) -> Result<PathBuf, String> {
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    let connection = zbus::Connection::session()
        .await
        .map_err(|error| format!("Could not connect to the screenshot portal: {error}"))?;
    let signal_rule = zbus::MatchRule::try_from(
        "type='signal',interface='org.freedesktop.portal.Request',member='Response'",
    )
    .map_err(|error| format!("Could not create screenshot portal signal rule: {error}"))?;
    let mut signals = zbus::MessageStream::for_match_rule(signal_rule, &connection, Some(8))
        .await
        .map_err(|error| format!("Could not listen for screenshot portal responses: {error}"))?;
    let options = HashMap::from([("interactive", Value::Bool(false))]);
    let reply = connection
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Screenshot"),
            "Screenshot",
            &("", options),
        )
        .await
        .map_err(|error| format!("Screenshot portal request failed: {error}"))?;
    let request_path: OwnedObjectPath = reply
        .body()
        .deserialize()
        .map_err(|error| format!("Could not read screenshot portal request path: {error}"))?;

    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let message = signals
                .try_next()
                .await
                .map_err(|error| format!("Could not receive screenshot portal response: {error}"))?
                .ok_or_else(|| {
                    "Screenshot portal response stream closed unexpectedly.".to_string()
                })?;
            let header = message.header();
            let is_response = header
                .path()
                .is_some_and(|path| path.as_str() == request_path.as_str())
                && header.interface().is_some_and(|interface| {
                    interface.as_str() == "org.freedesktop.portal.Request"
                })
                && header
                    .member()
                    .is_some_and(|member| member.as_str() == "Response");
            if !is_response {
                continue;
            }

            let (response, mut results): (u32, HashMap<String, OwnedValue>) = message
                .body()
                .deserialize()
                .map_err(|error| format!("Could not parse screenshot portal response: {error}"))?;
            if response != 0 {
                return Err(if response == 1 {
                    "Screenshot was cancelled.".to_string()
                } else {
                    format!("Screenshot portal returned response {response}.")
                });
            }
            let uri = results.remove("uri").ok_or_else(|| {
                "Screenshot portal response did not contain a file URI.".to_string()
            })?;
            let uri = String::try_from(uri).map_err(|error| {
                format!("Screenshot portal returned an invalid file URI: {error}")
            })?;
            let source_path = local_file_path_from_uri(&uri)?;
            fs::copy(&source_path, output_path)
                .map_err(|error| format!("Could not save portal screenshot: {error}"))?;

            let mut file = fs::File::open(output_path)
                .map_err(|error| format!("Could not verify portal screenshot: {error}"))?;
            let mut signature = [0_u8; 8];
            file.read_exact(&mut signature)
                .map_err(|error| format!("Could not read portal screenshot header: {error}"))?;
            if signature != [137, 80, 78, 71, 13, 10, 26, 10] {
                let _ = fs::remove_file(output_path);
                return Err("Screenshot portal returned a file that is not a PNG.".to_string());
            }
            return Ok(output_path.to_path_buf());
        }
    })
    .await
    .map_err(|_| "Timed out waiting for the screenshot portal.".to_string())?
}

fn local_file_path_from_uri(uri: &str) -> Result<PathBuf, String> {
    let encoded_path = uri
        .strip_prefix("file://")
        .filter(|path| path.starts_with('/'))
        .ok_or_else(|| "Screenshot portal returned a non-local file URI.".to_string())?;
    let bytes = encoded_path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = bytes
                .get(index + 1)
                .and_then(|byte| hex_digit(*byte))
                .ok_or_else(|| "Screenshot portal returned malformed URI encoding.".to_string())?;
            let low = bytes
                .get(index + 2)
                .and_then(|byte| hex_digit(*byte))
                .ok_or_else(|| "Screenshot portal returned malformed URI encoding.".to_string())?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    if decoded.contains(&0) {
        return Err("Screenshot portal URI contains an invalid null byte.".to_string());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn capture_smithay_nested_screenshot(ipc_socket: &Path) -> Result<PathBuf, String> {
    capture_smithay_screenshot_to(ipc_socket, &home_directory().join("Pictures/Screenshots"))
}

fn capture_smithay_screenshot_to(
    ipc_socket: &Path,
    screenshots_dir: &Path,
) -> Result<PathBuf, String> {
    let mut stream = UnixStream::connect(ipc_socket)
        .map_err(|error| format!("Could not connect to Smithay screenshot service: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|error| format!("Could not configure Smithay screenshot request: {error}"))?;
    stream
        .write_all(b"capture\n")
        .map_err(|error| format!("Could not request a Smithay screenshot: {error}"))?;

    let mut response_line = String::new();
    BufReader::new(stream)
        .read_line(&mut response_line)
        .map_err(|error| format!("Could not read Smithay screenshot response: {error}"))?;
    let response: serde_json::Value = serde_json::from_str(&response_line)
        .map_err(|error| format!("Smithay returned an invalid screenshot response: {error}"))?;
    if response.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(response
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Smithay rejected the screenshot request.")
            .to_string());
    }
    let source_path = response
        .get("path")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| "Smithay screenshot response did not contain a file path.".to_string())?;

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !source_path.is_file() {
        if std::time::Instant::now() >= deadline {
            return Err("Smithay did not finish capturing the screen in time.".to_string());
        }
        thread::sleep(Duration::from_millis(30));
    }
    let mut source_file = fs::File::open(&source_path)
        .map_err(|error| format!("Could not open Smithay screenshot: {error}"))?;
    let mut png_signature = [0; 8];
    source_file
        .read_exact(&mut png_signature)
        .map_err(|error| format!("Could not read Smithay screenshot header: {error}"))?;
    if png_signature != *b"\x89PNG\r\n\x1a\n" {
        return Err("Smithay created a file that is not a PNG screenshot.".to_string());
    }

    fs::create_dir_all(screenshots_dir)
        .map_err(|error| format!("Could not create screenshot directory: {error}"))?;
    let output_path = screenshots_dir.join(
        source_path
            .file_name()
            .ok_or_else(|| "Smithay screenshot path has no file name.".to_string())?,
    );
    fs::copy(&source_path, &output_path)
        .map_err(|error| format!("Could not save Smithay screenshot: {error}"))?;
    fs::remove_file(&source_path)
        .map_err(|error| format!("Could not clean up temporary screenshot: {error}"))?;
    Ok(output_path)
}

fn validate_wayland_screenshot_session(
    wayland_display: Option<&std::ffi::OsStr>,
) -> Result<(), &'static str> {
    if wayland_display.is_some_and(|display| !display.is_empty()) {
        Ok(())
    } else {
        Err("Screenshot capture requires a Wayland compositor with screencopy support.")
    }
}

fn voice_mode_flag_path() -> Result<PathBuf, String> {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return Ok(PathBuf::from(runtime_dir).join("flowork-voice-mode.enabled"));
    }

    let output = Command::new("id")
        .arg("-u")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Could not determine the current user ID: {error}"))?;
    if !output.status.success() {
        return Err("Could not determine the current user ID.".to_string());
    }
    let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if uid.is_empty() || !uid.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("The current user ID is not a valid number.".to_string());
    }
    Ok(PathBuf::from("/run/user")
        .join(uid)
        .join("flowork-voice-mode.enabled"))
}

fn set_voice_mode_enabled(enabled: bool) -> Result<(), String> {
    let flag_path = voice_mode_flag_path()?;
    if enabled {
        let parent = flag_path
            .parent()
            .ok_or_else(|| "Voice mode flag has no parent directory.".to_string())?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not prepare voice mode flag: {error}"))?;
        fs::write(&flag_path, b"enabled\n")
            .map_err(|error| format!("Could not enable voice output: {error}"))?;
    } else {
        match fs::remove_file(&flag_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Could not disable voice output: {error}")),
        }
    }
    Ok(())
}

fn speak_agent_reply(response: &str, reset: bool) -> Result<(), String> {
    if !voice_mode_flag_path()?.is_file() {
        return Ok(());
    }
    let text = response.trim();
    if text.is_empty() {
        return Ok(());
    }

    let payload = serde_json::json!({ "text": text, "reset": reset }).to_string();
    let mut child = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--max-time",
            "8",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            "http://127.0.0.1:8998/stream/push",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start voice output request: {error}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Could not send text to voice output.".to_string())?;
    stdin
        .write_all(payload.as_bytes())
        .map_err(|error| format!("Could not send text to voice output: {error}"))?;
    drop(stdin);

    let output = child
        .wait_with_output()
        .map_err(|error| format!("Could not receive voice output response: {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("Voice output request exited with {}.", output.status)
        } else {
            format!("Voice output failed: {detail}")
        });
    }
    Ok(())
}

fn workflow_input_spec(workflow_id: i32) -> Option<WorkflowInputSpec> {
    const AUDIO_EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "ogg", "m4a", "aac", "opus"];
    const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"];
    const AUDIO_AND_IMAGE_EXTENSIONS: &[&str] = &[
        "wav", "mp3", "flac", "ogg", "m4a", "aac", "opus", "png", "jpg", "jpeg", "webp", "bmp",
        "tif", "tiff",
    ];
    match workflow_id {
        1 => Some(WorkflowInputSpec {
            title: "Choose audio for Vocal Master",
            filter: "Audio files: .wav, .mp3, .flac, .ogg, .m4a, .aac, .opus",
            extensions: AUDIO_EXTENSIONS,
            minimum_selected_files: 1,
            text_hint: "",
            text_required: false,
        }),
        2 => Some(WorkflowInputSpec {
            title: "Choose audio for Stem Split",
            filter: "Audio files: .wav, .mp3, .flac, .ogg, .m4a, .aac, .opus",
            extensions: AUDIO_EXTENSIONS,
            minimum_selected_files: 1,
            text_hint: "",
            text_required: false,
        }),
        3 => Some(WorkflowInputSpec {
            title: "Choose audio for Suno 59s",
            filter: "Audio files: .wav, .mp3, .flac, .ogg, .m4a, .aac, .opus",
            extensions: AUDIO_EXTENSIONS,
            minimum_selected_files: 1,
            text_hint: "",
            text_required: false,
        }),
        4 => Some(WorkflowInputSpec {
            title: "Create Title Generator output",
            filter: "Enter a title or select one audio file",
            extensions: AUDIO_EXTENSIONS,
            minimum_selected_files: 0,
            text_hint: "Title or audio file",
            text_required: false,
        }),
        5 => Some(WorkflowInputSpec {
            title: "Choose image for Background Remove",
            filter: "Image files: .png, .jpg, .jpeg, .webp, .bmp, .tif, .tiff",
            extensions: IMAGE_EXTENSIONS,
            minimum_selected_files: 1,
            text_hint: "",
            text_required: false,
        }),
        6 => Some(WorkflowInputSpec {
            title: "Choose two images for Suno Cover",
            filter: "Select two images with successive clicks, then enter the cover title",
            extensions: IMAGE_EXTENSIONS,
            minimum_selected_files: 2,
            text_hint: "Main cover title (required)",
            text_required: true,
        }),
        7 => Some(WorkflowInputSpec {
            title: "Choose audio and image(s) for 4K Render",
            filter: "Select one audio file and at least one image with successive clicks",
            extensions: AUDIO_AND_IMAGE_EXTENSIONS,
            minimum_selected_files: 2,
            text_hint: "",
            text_required: false,
        }),
        8 => Some(WorkflowInputSpec {
            title: "Choose audio for Track Split",
            filter: "Audio files: .wav, .mp3, .flac, .ogg, .m4a, .aac, .opus",
            extensions: AUDIO_EXTENSIONS,
            minimum_selected_files: 1,
            text_hint: "",
            text_required: false,
        }),
        _ => None,
    }
}

fn validate_workflow_input(path: &Path, spec: WorkflowInputSpec) -> Result<(), String> {
    if !path.is_file() {
        return Err("Choose an existing file.".to_string());
    }

    if !workflow_input_extension_allowed(path, spec) {
        return Err(format!("Choose a file matching {}.", spec.filter));
    }

    Ok(())
}

fn clear_workflow_selection(
    pending: &mut Option<(i32, WorkflowInputSpec)>,
    selection_extensions: &mut Option<&'static [&'static str]>,
    selected_paths: &mut Vec<PathBuf>,
    anchor_index: &mut Option<usize>,
) {
    pending.take();
    *selection_extensions = None;
    selected_paths.clear();
    *anchor_index = None;
}

fn workflow_input_extension_allowed(path: &Path, spec: WorkflowInputSpec) -> bool {
    path_has_allowed_extension(path, spec.extensions)
}

fn validate_workflow_selection(
    workflow_id: i32,
    paths: &[PathBuf],
    text: &str,
) -> Result<(), String> {
    let spec = workflow_input_spec(workflow_id)
        .ok_or_else(|| format!("Unknown desktop workflow menu: {workflow_id}."))?;
    for path in paths {
        validate_workflow_input(path, spec)?;
    }

    match workflow_id {
        1..=3 | 5 | 8 if paths.len() == 1 => Ok(()),
        1..=3 | 5 | 8 => Err("Select exactly one supported input file.".to_string()),
        4 if paths.len() > 1 => Err("Select no more than one audio file.".to_string()),
        4 if !paths.is_empty() && !text.trim().is_empty() => {
            Err("Choose a title or an audio file, not both.".to_string())
        }
        4 if paths.is_empty() && text.trim().is_empty() => {
            Err("Enter a title or select one audio file.".to_string())
        }
        4 => Ok(()),
        6 if paths.len() != 2 => Err("Select exactly two images for Suno Cover.".to_string()),
        6 if text.trim().is_empty() => Err("Enter the main title for the cover.".to_string()),
        6 => Ok(()),
        7 => {
            let audio_count = paths
                .iter()
                .filter(|path| {
                    path_has_allowed_extension(
                        path,
                        &["wav", "mp3", "flac", "ogg", "m4a", "aac", "opus"],
                    )
                })
                .count();
            let image_count = paths
                .iter()
                .filter(|path| {
                    path_has_allowed_extension(
                        path,
                        &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
                    )
                })
                .count();
            if audio_count != 1 || image_count == 0 || paths.len() != audio_count + image_count {
                Err("Select exactly one audio file and at least one image.".to_string())
            } else {
                Ok(())
            }
        }
        _ => Err(format!("Unknown desktop workflow menu: {workflow_id}.")),
    }
}

fn path_has_allowed_extension(path: &Path, extensions: &[&str]) -> bool {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    extensions
        .iter()
        .any(|allowed| extension.eq_ignore_ascii_case(allowed))
}

fn build_spatial_workflow_command(
    workflow_id: i32,
    inputs: &[PathBuf],
    text: &str,
) -> Result<Command, String> {
    let mut command = match workflow_id {
        1 => Command::new("/opt/floworkos/bin/flowork-vocal-master"),
        2 | 5 => Command::new("/opt/floworkos/bin/flowork-transformer"),
        3 => Command::new("/opt/floworkos/bin/flowork-suno-59s"),
        4 => Command::new("/usr/bin/python3"),
        6 => Command::new("/opt/floworkos/bin/flowork-suno-cover"),
        7 => {
            let installed_renderer = Path::new("/opt/floworkos/bin/flowork-render-4k");
            if installed_renderer.is_file() {
                Command::new(installed_renderer)
            } else {
                let source_renderer = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../flowork-runtime/bin/flowork-render-4k");
                if !source_renderer.is_file() {
                    return Err("The Flowork 4K Render launcher is not installed.".into());
                }
                Command::new(source_renderer)
            }
        }
        8 => Command::new("/opt/floworkos/bin/flowork-track-split"),
        _ => return Err(format!("Unknown desktop workflow menu: {workflow_id}.")),
    };

    match workflow_id {
        1 | 3 | 8 => {
            command.arg(
                inputs
                    .first()
                    .ok_or_else(|| "Choose an audio file first.".to_string())?,
            );
        }
        2 => {
            command.arg("split-stem").arg(
                inputs
                    .first()
                    .ok_or_else(|| "Choose an audio file first.".to_string())?,
            );
        }
        4 => {
            command.arg("/opt/floworkos/engine/title_generator/title_generator.py");
            if let Some(input) = inputs.first() {
                command.arg(input);
            } else {
                command.arg(text.trim());
            }
        }
        5 => {
            command.arg("remove-bg").arg(
                inputs
                    .first()
                    .ok_or_else(|| "Choose an image file first.".to_string())?,
            );
        }
        6 => {
            let left_image = inputs
                .first()
                .ok_or_else(|| "Choose two images for Suno Cover.".to_string())?;
            let right_image = inputs
                .get(1)
                .ok_or_else(|| "Choose two images for Suno Cover.".to_string())?;
            command
                .arg(left_image)
                .arg(right_image)
                .arg("--title")
                .arg(text.trim());
        }
        7 => {
            let audio = inputs
                .iter()
                .find(|path| {
                    path_has_allowed_extension(
                        path,
                        &["wav", "mp3", "flac", "ogg", "m4a", "aac", "opus"],
                    )
                })
                .ok_or_else(|| "Choose one audio file for 4K Render.".to_string())?;
            command.arg("--audio").arg(audio);
            for image in inputs.iter().filter(|path| {
                path_has_allowed_extension(
                    path,
                    &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
                )
            }) {
                command.arg("--image").arg(image);
            }
        }
        _ => return Err(format!("Unknown desktop workflow menu: {workflow_id}.")),
    }

    command.stdin(Stdio::null());
    Ok(command)
}

fn run_spatial_workflow(
    workflow_id: i32,
    inputs: Vec<PathBuf>,
    text: String,
    error_sender: Sender<(String, String)>,
) {
    let label = match workflow_id {
        1 => "Vocal Master",
        2 => "Stem Split",
        3 => "Suno 59s",
        4 => "Title Generator",
        5 => "Background Remove",
        6 => "Suno Cover",
        7 => "4K Render",
        8 => "Track Split",
        _ => "Desktop workflow",
    };

    std::thread::spawn(move || {
        let mut command = match build_spatial_workflow_command(workflow_id, &inputs, &text) {
            Ok(command) => command,
            Err(error) => {
                show_workflow_error(&error_sender, label, error);
                return;
            }
        };

        match command.status() {
            Ok(status) if status.success() => {}
            Ok(status) => show_workflow_error(
                &error_sender,
                label,
                format!("The workflow exited with status {status}."),
            ),
            Err(error) => show_workflow_error(
                &error_sender,
                label,
                format!("Could not launch workflow: {error}"),
            ),
        }
    });
}

fn show_workflow_error(sender: &Sender<(String, String)>, label: &str, message: String) {
    eprintln!("[Flowork workflow] {label}: {message}");
    if let Err(error) = sender.send((format!("Flowork {label}"), message)) {
        eprintln!("[Flowork workflow] Could not notify the desktop UI: {error}");
    }
}

fn to_slint_running_apps(windows: &[RunningWindow]) -> ModelRc<RunningAppEntry> {
    let entries = windows
        .iter()
        .map(|window| RunningAppEntry {
            window_id: SharedString::from(window.id.as_str()),
            title: SharedString::from(display_title(&window.title)),
            focused: window.focused,
            minimized: window.minimized,
            maximized: window.maximized,
            fullscreen: window.fullscreen,
            switcher_active: window.switcher_active,
            switcher_selected: window.switcher_selected,
        })
        .collect::<Vec<_>>();
    ModelRc::new(VecModel::from(entries))
}

fn refresh_running_apps_async(
    ui_weak: slint::Weak<MainWindow>,
    header_weak: slint::Weak<HeaderWindow>,
    refreshing: Arc<AtomicBool>,
) {
    if refreshing
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    let refreshing_on_spawn_error = Arc::clone(&refreshing);
    let spawn_result = thread::Builder::new()
        .name("flowork-window-tracker".to_string())
        .spawn(move || {
            let result = list_running_windows();
            let refreshing_on_ui_thread = Arc::clone(&refreshing);
            if let Err(error) = slint::invoke_from_event_loop(move || {
                refreshing_on_ui_thread.store(false, Ordering::Release);
                match result {
                    Ok(windows) => {
                        let running_apps = to_slint_running_apps(&windows);
                        let selected_title = windows
                            .iter()
                            .find(|window| window.switcher_selected)
                            .map(|window| display_title(&window.title))
                            .unwrap_or_default();
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_switcher_open(
                                windows.iter().any(|window| window.switcher_active),
                            );
                            ui.set_switcher_selected_title(SharedString::from(selected_title));
                            ui.set_running_apps(running_apps.clone());
                        }
                        if let Some(header) = header_weak.upgrade() {
                            header.set_running_apps(running_apps);
                        }
                    }
                    Err(error) => eprintln!("[Flowork window tracker] {error}"),
                }
            }) {
                eprintln!("[Flowork window tracker] Could not update the window list: {error}");
                refreshing.store(false, Ordering::Release);
            }
        });
    if let Err(error) = spawn_result {
        eprintln!("[Flowork window tracker] Could not start window-list refresh: {error}");
        refreshing_on_spawn_error.store(false, Ordering::Release);
    }
}

fn run_window_action_async<F>(
    ui_weak: slint::Weak<MainWindow>,
    action_name: &'static str,
    action: F,
) where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    let ui_weak_on_spawn_error = ui_weak.clone();
    let spawn_result = thread::Builder::new()
        .name(format!("flowork-window-{action_name}"))
        .spawn(move || {
            if let Err(error) = action() {
                eprintln!("[Flowork window tracker] {action_name}: {error}");
                let message = format!("{action_name}: {error}");
                if let Err(event_error) = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_launcher_status_is_error(true);
                        ui.set_launcher_status_message(SharedString::from(message));
                    }
                }) {
                    eprintln!(
                        "[Flowork window tracker] Could not report {action_name} failure: {event_error}"
                    );
                }
            }
        });
    if let Err(error) = spawn_result {
        let message = format!("Could not start {action_name}: {error}");
        eprintln!("[Flowork window tracker] {message}");
        if let Some(ui) = ui_weak_on_spawn_error.upgrade() {
            ui.set_launcher_status_is_error(true);
            ui.set_launcher_status_message(SharedString::from(message));
        }
    }
}

fn to_slint_app_model(items: &[AppItem]) -> ModelRc<AppEntry> {
    let entries: Vec<AppEntry> = items
        .iter()
        .map(|app| AppEntry {
            id: SharedString::from(app.id.as_str()),
            name: SharedString::from(app.name.as_str()),
            category: SharedString::from(app.category.as_str()),
            description: SharedString::from(app.description.as_str()),
            exec_display: SharedString::from(app.program.as_str()),
            is_internal_file_browser: app.is_internal_file_browser,
        })
        .collect();
    ModelRc::new(VecModel::from(entries))
}

fn to_slint_menu_model(items: &[MenuAction]) -> ModelRc<ContextMenuEntry> {
    let entries: Vec<ContextMenuEntry> = items
        .iter()
        .map(|item| ContextMenuEntry {
            id: SharedString::from(item.id.as_str()),
            label: SharedString::from(item.label.as_str()),
            shortcut: SharedString::from(item.shortcut.as_str()),
            enabled: item.enabled,
            danger: item.danger,
            separator_after: item.separator_after,
            checked: item.checked,
            reason: SharedString::from(item.reason.as_str()),
            has_submenu: item.has_submenu,
        })
        .collect();
    ModelRc::new(VecModel::from(entries))
}

fn to_slint_task_process_model(processes: &[ProcessInfo]) -> ModelRc<TaskProcessEntry> {
    let entries = processes
        .iter()
        .map(|process| TaskProcessEntry {
            pid: process.pid as i32,
            name: SharedString::from(process.name.as_str()),
            cpu: SharedString::from(
                process
                    .cpu_percent
                    .map(|value| format!("{value:.1}%"))
                    .unwrap_or_else(|| "—".into()),
            ),
            memory: SharedString::from(format_bytes(process.resident_memory_bytes)),
            state: SharedString::from(process.state.to_string()),
        })
        .collect::<Vec<_>>();
    ModelRc::new(VecModel::from(entries))
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn format_cpu_percent(value: Option<f32>) -> String {
    value
        .map(|percent| format!("{percent:.1}%"))
        .unwrap_or_else(|| "Collecting baseline…".into())
}

fn sync_task_process_list(ui: &MainWindow, state: &TaskManagerUiState) {
    let Some(snapshot) = state.snapshot.as_ref() else {
        ui.set_task_manager_processes(ModelRc::new(VecModel::from(Vec::new())));
        return;
    };
    let processes = filter_and_sort_processes(
        &snapshot.processes,
        &state.query,
        state.sort_by,
        state.descending,
    );
    ui.set_task_manager_processes(to_slint_task_process_model(&processes));
}

fn apply_task_manager_snapshot(
    ui: &MainWindow,
    state: &mut TaskManagerUiState,
    snapshot: SystemMetricsSnapshot,
) {
    let aggregate_cpu = snapshot
        .cpu_usage
        .iter()
        .find(|usage| usage.name == "cpu")
        .map(|usage| usage.percent);
    let per_core_cpu = snapshot
        .cpu_usage
        .iter()
        .filter(|usage| usage.name != "cpu")
        .map(|usage| format!("{} {:.1}%", usage.name, usage.percent))
        .collect::<Vec<_>>()
        .join(" · ");
    ui.set_task_manager_cpu_summary(SharedString::from(if per_core_cpu.is_empty() {
        format_cpu_percent(aggregate_cpu)
    } else {
        format!("{} · {per_core_cpu}", format_cpu_percent(aggregate_cpu))
    }));

    match &snapshot.memory_usage {
        Some(memory) => {
            ui.set_task_manager_memory_summary(SharedString::from(format!(
                "{} used / {} total · {} free",
                format_bytes(memory.total_bytes.saturating_sub(memory.available_bytes)),
                format_bytes(memory.total_bytes),
                format_bytes(memory.available_bytes)
            )));
            ui.set_task_manager_swap_summary(SharedString::from(format!(
                "{} used / {} total",
                format_bytes(
                    memory
                        .swap_total_bytes
                        .saturating_sub(memory.swap_free_bytes)
                ),
                format_bytes(memory.swap_total_bytes)
            )));
        }
        None => {
            ui.set_task_manager_memory_summary(SharedString::from("Unavailable"));
            ui.set_task_manager_swap_summary(SharedString::from("Unavailable"));
        }
    }

    let disk_read = snapshot
        .disk_io
        .iter()
        .fold(0_u64, |total, disk| total.saturating_add(disk.read_bytes));
    let disk_written = snapshot.disk_io.iter().fold(0_u64, |total, disk| {
        total.saturating_add(disk.written_bytes)
    });
    ui.set_task_manager_disk_summary(SharedString::from(format!(
        "Read {} · written {}",
        format_bytes(disk_read),
        format_bytes(disk_written)
    )));

    let received = snapshot.network_io.iter().fold(0_u64, |total, interface| {
        total.saturating_add(interface.received_bytes)
    });
    let transmitted = snapshot.network_io.iter().fold(0_u64, |total, interface| {
        total.saturating_add(interface.transmitted_bytes)
    });
    ui.set_task_manager_network_summary(SharedString::from(format!(
        "RX {} · TX {}",
        format_bytes(received),
        format_bytes(transmitted)
    )));

    let gpu = if snapshot.gpu_busy_percent.is_empty() {
        "GPU unavailable".to_string()
    } else {
        snapshot
            .gpu_busy_percent
            .iter()
            .map(|(name, percent)| format!("{name} {percent}%"))
            .collect::<Vec<_>>()
            .join(" · ")
    };
    ui.set_task_manager_gpu_summary(SharedString::from(gpu));
    let temperatures = if snapshot.temperatures.is_empty() {
        "Temperature unavailable".to_string()
    } else {
        snapshot
            .temperatures
            .iter()
            .map(|temperature| {
                format!(
                    "{} {:.1}°C",
                    temperature.label,
                    temperature.milli_celsius as f64 / 1000.0
                )
            })
            .collect::<Vec<_>>()
            .join(" · ")
    };
    ui.set_task_manager_temperature_summary(SharedString::from(temperatures));

    state.snapshot = Some(snapshot);
    sync_task_process_list(ui, state);
    ui.set_task_manager_error(SharedString::default());
}

fn process_sort_from_label(label: &str) -> Option<ProcessSort> {
    match label {
        "PID" => Some(ProcessSort::Pid),
        "Name" => Some(ProcessSort::Name),
        "CPU" => Some(ProcessSort::Cpu),
        "Memory" => Some(ProcessSort::Memory),
        _ => None,
    }
}

impl TaskManagerWorker {
    fn start() -> Result<Self, String> {
        let (command_sender, command_receiver) = mpsc::channel();
        let (event_sender, event_receiver) = mpsc::channel();
        thread::Builder::new()
            .name("flowork-task-manager".into())
            .spawn(move || {
                let mut sampler = match host_task_manager_sampler() {
                    Ok(sampler) => sampler,
                    Err(error) => {
                        if event_sender
                            .send(TaskManagerEvent::WorkerFailed(error))
                            .is_err()
                        {
                            eprintln!("[Flowork task manager] UI event receiver is unavailable");
                        }
                        return;
                    }
                };
                while let Ok(command) = command_receiver.recv() {
                    let event = match command {
                        TaskManagerCommand::Sample => {
                            TaskManagerEvent::Sample(sampler.sample().map_err(|error| {
                                format!("Could not sample system metrics: {error}")
                            }))
                        }
                        TaskManagerCommand::EndTask(pid) => TaskManagerEvent::ProcessAction {
                            pid,
                            force: false,
                            result: terminate_process(pid)
                                .map_err(|error| format!("Could not end PID {pid}: {error}")),
                        },
                        TaskManagerCommand::ForceKill(pid) => TaskManagerEvent::ProcessAction {
                            pid,
                            force: true,
                            result: force_kill_process(pid)
                                .map_err(|error| format!("Could not kill PID {pid}: {error}")),
                        },
                    };
                    if event_sender.send(event).is_err() {
                        eprintln!("[Flowork task manager] UI event receiver is unavailable");
                        return;
                    }
                }
            })
            .map_err(|error| format!("Could not start Task Manager worker: {error}"))?;

        Ok(Self {
            commands: command_sender,
            events: event_receiver,
        })
    }
}

fn host_task_manager_sampler() -> Result<TaskManagerSampler, String> {
    let page_size_output = Command::new("getconf")
        .arg("PAGESIZE")
        .output()
        .map_err(|error| format!("Could not query system page size: {error}"))?;
    if !page_size_output.status.success() {
        return Err(format!(
            "Could not query system page size: {}",
            String::from_utf8_lossy(&page_size_output.stderr).trim()
        ));
    }
    let page_size = String::from_utf8_lossy(&page_size_output.stdout)
        .trim()
        .parse::<u64>()
        .map_err(|error| format!("Invalid system page size: {error}"))?;
    let logical_cpu_count = thread::available_parallelism()
        .map_err(|error| format!("Could not determine logical CPU count: {error}"))?
        .get();
    TaskManagerSampler::new(
        "/proc",
        "/sys/class/drm",
        "/sys/class/hwmon",
        page_size,
        logical_cpu_count,
    )
    .map_err(|error| format!("Could not initialize Task Manager sampler: {error}"))
}

fn to_slint_file_entry(idx: usize, entry: &FsEntry, selected: bool) -> FileEntry {
    FileEntry {
        index: idx as i32,
        name: SharedString::from(entry.name.as_str()),
        full_path: SharedString::from(entry.full_path.to_string_lossy().as_ref()),
        is_dir: entry.is_dir,
        is_symlink: entry.is_symlink,
        size_display: SharedString::from(entry.size_display.as_str()),
        type_label: SharedString::from(entry.type_label.as_str()),
        icon_kind: SharedString::from(entry.icon_kind.as_str()),
        spatial_group: SharedString::from(entry.spatial_group.as_str()),
        modified_display: SharedString::from(entry.modified_display.as_str()),
        selected,
    }
}

fn apply_system_status(ui: &MainWindow, snap: HostStatusSnapshot) {
    let service_bridge_label = ui.get_system_status().service_bridge_label;
    ui.set_system_status(SystemStatusData {
        clock_text: SharedString::from(snap.clock_text),
        wifi_label: SharedString::from(snap.wifi_label),
        wifi_connected: snap.wifi_connected,
        wifi_enabled: snap.wifi_enabled,
        wifi_radio_available: snap.wifi_radio_available,
        wifi_control_error: SharedString::from(snap.wifi_control_error),
        wifi_is_placeholder: snap.wifi_is_placeholder,
        volume_percent: snap.volume_percent,
        volume_label: SharedString::from(snap.volume_label),
        volume_muted: snap.volume_muted,
        volume_is_placeholder: snap.volume_is_placeholder,
        volume_control_error: SharedString::default(),
        battery_percent: snap.battery_percent,
        battery_label: SharedString::from(snap.battery_label),
        battery_is_placeholder: snap.battery_is_placeholder,
        brightness_percent: snap.brightness_percent,
        brightness_label: SharedString::from(snap.brightness_label),
        brightness_available: snap.brightness_available,
        brightness_device: SharedString::from(snap.brightness_device),
        brightness_maximum: snap.brightness_maximum.min(i32::MAX as u32) as i32,
        brightness_control_error: SharedString::from(snap.brightness_control_error),
        service_bridge_label,
    });
}

fn apply_bus_status(ui: &MainWindow, status: BusStatus) {
    let mut system_status = ui.get_system_status();
    system_status.service_bridge_label = SharedString::from(status.label());
    ui.set_system_status(system_status);
}

fn request_bus_status_refresh(commands: &ServiceCommandSender) {
    if let Err(error) = commands.refresh_bus_status() {
        eprintln!("[Flowork services] Could not request D-Bus status refresh: {error}");
    }
}

fn sync_header_status(ui: &MainWindow, header: &HeaderWindow) {
    let status = ui.get_system_status();
    header.set_wifi_enabled(status.wifi_enabled);
    header.set_wifi_radio_available(status.wifi_radio_available);
    header.set_wifi_control_error(status.wifi_control_error);
    header.set_wifi_label(status.wifi_label);
    header.set_wifi_is_placeholder(status.wifi_is_placeholder);
    header.set_audio_muted(status.volume_muted);
    header.set_volume_percent(status.volume_percent);
    header.set_volume_label(status.volume_label);
    header.set_volume_is_placeholder(status.volume_is_placeholder);
    header.set_volume_control_error(status.volume_control_error);
}

fn update_header_menu_region(ui_weak: slint::Weak<MainWindow>, open: bool) {
    run_window_action_async(ui_weak, "header-menu", move || set_header_menu_open(open));
}

fn refresh_system_status_async(
    ui_weak: slint::Weak<MainWindow>,
    header_weak: slint::Weak<HeaderWindow>,
    refreshing: Arc<AtomicBool>,
) {
    if refreshing
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    std::thread::spawn(move || {
        let snapshot = read_system_status();
        let refreshing_on_ui_thread = Arc::clone(&refreshing);
        if slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
                apply_system_status(&ui, snapshot);
                if let Some(header) = header_weak.upgrade() {
                    sync_header_status(&ui, &header);
                }
            }
            refreshing_on_ui_thread.store(false, Ordering::Release);
        })
        .is_err()
        {
            refreshing.store(false, Ordering::Release);
        }
    });
}

fn sync_volume_status(ui: &MainWindow, header: &HeaderWindow, control_error: Option<String>) {
    let ui_weak = ui.as_weak();
    let header_weak = header.as_weak();
    let spawn_result = thread::Builder::new()
        .name("flowork-volume-status".to_string())
        .spawn(move || {
            let volume = read_volume_status();
            if let Err(error) = slint::invoke_from_event_loop(move || {
                if let (Some(ui), Some(header)) = (ui_weak.upgrade(), header_weak.upgrade()) {
                    let mut status = ui.get_system_status();
                    status.volume_percent = volume.percent;
                    status.volume_label = SharedString::from(volume.label);
                    status.volume_muted = volume.muted;
                    status.volume_is_placeholder = volume.is_placeholder;
                    status.volume_control_error =
                        SharedString::from(control_error.unwrap_or_default());
                    ui.set_system_status(status);
                    sync_header_status(&ui, &header);
                }
            }) {
                eprintln!("[Flowork audio] Could not publish volume status: {error}");
            }
        });
    if let Err(error) = spawn_result {
        eprintln!("[Flowork audio] Could not start volume status worker: {error}");
    }
}

fn run_system_control_async(
    operation: impl FnOnce() -> Result<(), String> + Send + 'static,
    on_complete: impl Fn(Result<(), String>) + Send + Sync + 'static,
) {
    let on_complete = Arc::new(on_complete);
    let worker_callback = Arc::clone(&on_complete);
    let spawn_result = thread::Builder::new()
        .name("flowork-system-control".to_string())
        .spawn(move || {
            let result = operation();
            if let Err(error) = slint::invoke_from_event_loop(move || worker_callback(result)) {
                eprintln!("[Flowork system] Could not publish control result: {error}");
            }
        });
    if let Err(error) = spawn_result {
        on_complete(Err(format!(
            "Could not start system control worker: {error}"
        )));
    }
}

fn sync_launcher_ui(ui: &MainWindow, state: &mut LauncherState) {
    state.filtered = filter_apps(&state.catalog, &state.query, &state.category);
    ui.set_filtered_apps(to_slint_app_model(&state.filtered));
    ui.set_selected_app_index(0);
}

fn sync_context_menu_ui(ui: &MainWindow, state: &FileManagerState) {
    ui.set_context_menu_open(state.context_menu.open);
    ui.set_context_menu_items(to_slint_menu_model(&state.context_menu.items));
    ui.set_context_menu_active_index(state.context_menu.active_index as i32);
    ui.set_context_submenu_open(state.context_menu.submenu_open);
    ui.set_context_submenu_title(SharedString::from(
        state.context_menu.submenu_title.as_str(),
    ));
    ui.set_context_submenu_items(to_slint_menu_model(&state.context_menu.submenu_items));
}

fn sync_agent_ui(ui: &MainWindow, agent: &AgentController, fm: &FileManagerState) {
    ui.set_agent_chat_open(agent.chat_open);
    ui.set_agent_router_tab(SharedString::from(agent.router_tab.as_str()));
    ui.set_agent_active_session_title(SharedString::from(agent.active_session_title()));

    let workspace_label = fm
        .current_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| fm.current_dir.display().to_string());
    ui.set_agent_workspace_label(SharedString::from(workspace_label));
    ui.set_agent_has_attachment(agent.attached_path.is_some());
    ui.set_agent_attached_label(SharedString::from(agent.attached_label()));
    ui.set_agent_notice_message(SharedString::from(agent.notice_message.as_str()));

    let sessions: Vec<AgentSessionItem> = agent
        .filtered_sessions()
        .into_iter()
        .map(|s| AgentSessionItem {
            id: SharedString::from(s.id.as_str()),
            title: SharedString::from(s.title.as_str()),
            updated_display: SharedString::from(s.updated_display.as_str()),
            active: s.id == agent.active_session_id,
        })
        .collect();
    ui.set_agent_sessions(ModelRc::new(VecModel::from(sessions)));

    let messages: Vec<AgentMessageItem> = agent
        .active_session()
        .map(|s| {
            s.messages
                .iter()
                .map(|m| AgentMessageItem {
                    id: SharedString::from(m.id.as_str()),
                    is_user: m.role == MessageRole::User,
                    body: SharedString::from(m.body.as_str()),
                    checklist_text: SharedString::from(m.checklist_text.as_str()),
                    activity_text: SharedString::from(m.activity_text.as_str()),
                    code_lang: SharedString::from(m.code_lang.as_str()),
                    code_snippet: SharedString::from(m.code_snippet.as_str()),
                    attachment_label: SharedString::from(m.attachment_label.as_str()),
                    timestamp_display: SharedString::from(m.timestamp_display.as_str()),
                })
                .collect()
        })
        .unwrap_or_default();
    ui.set_agent_messages(ModelRc::new(VecModel::from(messages)));

    let flows: Vec<AgentFlowEntry> = default_flow_presets()
        .into_iter()
        .map(|f| AgentFlowEntry {
            id: SharedString::from(f.id),
            title: SharedString::from(f.title),
            description: SharedString::from(f.description),
            prompt: SharedString::from(f.prompt),
        })
        .collect();
    ui.set_agent_flows(ModelRc::new(VecModel::from(flows)));

    let profiles: Vec<AgentProfileEntry> = build_agent_profiles(&fm.current_dir)
        .into_iter()
        .map(|p| AgentProfileEntry {
            id: SharedString::from(p.id),
            name: SharedString::from(p.name),
            status: SharedString::from(p.status),
            detail: SharedString::from(p.detail),
            active: p.active,
            available: p.available,
        })
        .collect();
    ui.set_agent_profiles(ModelRc::new(VecModel::from(profiles)));

    let tools: Vec<AgentToolEntry> = build_tool_statuses(&fm.caps)
        .into_iter()
        .map(|t| AgentToolEntry {
            name: SharedString::from(t.name),
            status: SharedString::from(t.status),
            available: t.available,
        })
        .collect();
    ui.set_agent_tool_statuses(ModelRc::new(VecModel::from(tools)));
}

fn copy_text_to_system_clipboard(text: &str) -> String {
    match copy_text_to_wayland_clipboard(text) {
        Ok(()) => "Copied code snippet to Wayland clipboard.".to_string(),
        Err(err) => format!("Could not copy code snippet to Wayland clipboard: {}", err),
    }
}

fn sync_sidebar_ui(ui: &MainWindow, state: &FileManagerState) {
    let place_items: Vec<PlaceItem> = state
        .places
        .iter()
        .map(|p| PlaceItem {
            id: SharedString::from(p.id.as_str()),
            label: SharedString::from(p.label.as_str()),
            path: SharedString::from(p.path.to_string_lossy().as_ref()),
            exists: p.exists,
            icon_kind: SharedString::from(p.icon_kind.as_str()),
        })
        .collect();
    ui.set_places(ModelRc::new(VecModel::from(place_items)));

    let storage_items: Vec<StorageItem> = state
        .storage
        .iter()
        .map(|v| StorageItem {
            name: SharedString::from(v.name.as_str()),
            mount_point: SharedString::from(v.mount_point.to_string_lossy().as_ref()),
            usage_display: SharedString::from(v.usage_display.as_str()),
            used_ratio: v.used_ratio,
        })
        .collect();
    ui.set_storage_volumes(ModelRc::new(VecModel::from(storage_items)));

    let fav_items: Vec<FavoriteItem> = state
        .favorites
        .iter()
        .map(|f| FavoriteItem {
            label: SharedString::from(f.label.as_str()),
            path: SharedString::from(f.path.to_string_lossy().as_ref()),
            exists: f.exists,
        })
        .collect();
    ui.set_favorites(ModelRc::new(VecModel::from(fav_items)));

    let tag_summaries = summarize_tags(&state.tag_map);
    let tag_items: Vec<TagItem> = tag_summaries
        .iter()
        .map(|t| TagItem {
            name: SharedString::from(t.name.as_str()),
            dot_color: parse_hex_color(&t.color_hex),
            count: t.count as i32,
            active: state
                .active_tag_filter
                .as_deref()
                .map(|a| a.eq_ignore_ascii_case(&t.name))
                .unwrap_or(false),
        })
        .collect();
    ui.set_tags(ModelRc::new(VecModel::from(tag_items)));
}

fn sync_selection_and_preview_ui(ui: &MainWindow, state: &FileManagerState) {
    let mut all_models = Vec::with_capacity(state.entries.len());
    let mut dir_models = Vec::new();
    let mut file_models = Vec::new();

    for (idx, entry) in state.entries.iter().enumerate() {
        let is_allowed_file = entry.is_dir
            || state
                .selection_extensions
                .map(|extensions| path_has_allowed_extension(&entry.full_path, extensions))
                .unwrap_or(true);
        if !is_allowed_file {
            continue;
        }

        let is_selected = state.selected_paths.contains(&entry.full_path);
        let slint_entry = to_slint_file_entry(idx, entry, is_selected);
        if entry.is_dir {
            dir_models.push(slint_entry.clone());
        } else {
            file_models.push(slint_entry.clone());
        }
        all_models.push(slint_entry);
    }

    ui.set_all_file_entries(ModelRc::new(VecModel::from(all_models)));
    ui.set_dir_file_entries(ModelRc::new(VecModel::from(dir_models)));
    ui.set_regular_file_entries(ModelRc::new(VecModel::from(file_models)));
    ui.set_selected_file_count(state.selected_paths.len() as i32);

    let preview = build_preview_info(
        &state.current_dir,
        &state.entries,
        &state.selected_paths,
        &state.tag_map,
        &state.caps,
    );

    let image_path = preview.image_path.clone();

    ui.set_file_preview(PreviewData {
        title: SharedString::from(preview.title),
        type_label: SharedString::from(preview.type_label),
        size_display: SharedString::from(preview.size_display),
        modified_display: SharedString::from(preview.modified_display),
        path_display: SharedString::from(preview.path_display),
        symlink_display: SharedString::from(preview.symlink_display),
        tags_display: SharedString::from(preview.tags_display),
        preview_kind: SharedString::from(preview.preview_kind),
        text_snippet: SharedString::from(preview.text_snippet),
        has_image: false,
        preview_image: Image::default(),
        can_open_in_editor: preview.can_open_in_editor,
        editor_reason: SharedString::from(preview.editor_reason),
        can_run_preview: preview.can_run_preview,
        preview_reason: SharedString::from(preview.preview_reason),
        share_reason: SharedString::from(preview.share_reason),
    });
    if let Some(path) = image_path {
        request_image_thumbnail(ui.as_weak(), path);
    }

    match &state.clipboard {
        Some(cb) => {
            let mode = match cb.mode {
                ClipboardMode::Copy => "Internal clipboard (Copy)",
                ClipboardMode::Cut => "Internal clipboard (Cut)",
            };
            ui.set_has_clipboard(true);
            ui.set_clipboard_status(SharedString::from(format!(
                "{}: {} item(s)",
                mode,
                cb.source_paths.len()
            )));
        }
        None => {
            ui.set_has_clipboard(false);
            ui.set_clipboard_status(SharedString::default());
        }
    }
}

fn request_image_thumbnail(ui: slint::Weak<MainWindow>, source: PathBuf) {
    static IN_PROGRESS: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    let in_progress = IN_PROGRESS.get_or_init(|| Mutex::new(BTreeSet::new()));
    let inserted = match in_progress.lock() {
        Ok(mut paths) => paths.insert(source.clone()),
        Err(error) => {
            eprintln!("[Flowork file manager] Thumbnail request state unavailable: {error}");
            return;
        }
    };
    if !inserted {
        return;
    }

    let source_for_worker = source.clone();
    let worker_source = source.clone();
    let spawn_result = thread::Builder::new()
        .name("flowork-thumbnail".into())
        .spawn(move || {
            let result = create_thumbnail(&worker_source).and_then(|path| {
                let pixels = image::open(path)
                    .map_err(std::io::Error::other)?
                    .into_rgba8();
                let (width, height) = (pixels.width(), pixels.height());
                Ok((width, height, pixels.into_raw()))
            });
            if let Some(paths) = IN_PROGRESS.get() {
                match paths.lock() {
                    Ok(mut paths) => {
                        paths.remove(&worker_source);
                    }
                    Err(error) => eprintln!(
                        "[Flowork file manager] Could not release thumbnail request: {error}"
                    ),
                }
            }
            match result {
                Ok((width, height, pixels)) => {
                    let source_display = source_for_worker.display().to_string();
                    if let Err(error) = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui.upgrade() {
                            let mut preview = ui.get_file_preview();
                            if preview.path_display.as_str() == source_display {
                                preview.has_image = true;
                                preview.preview_image = Image::from_rgba8(SharedPixelBuffer::<
                                    Rgba8Pixel,
                                >::clone_from_slice(
                                    &pixels, width, height
                                ));
                                ui.set_file_preview(preview);
                            }
                        }
                    }) {
                        eprintln!("[Flowork file manager] Could not display thumbnail: {error}");
                    }
                }
                Err(error) => eprintln!(
                    "[Flowork file manager] Could not create thumbnail for {}: {error}",
                    source_for_worker.display()
                ),
            }
        });
    if let Err(error) = spawn_result {
        if let Ok(mut paths) = in_progress.lock() {
            paths.remove(&source);
        }
        eprintln!(
            "[Flowork file manager] Could not start thumbnail worker for {}: {error}",
            source.display()
        );
    }
}

fn watch_directory(state: &mut FileManagerState, directory: &Path) -> Option<String> {
    if state.watched_dir.as_deref() == Some(directory) {
        return None;
    }

    let mut errors = Vec::new();
    if let (Some(watcher), Some(previous)) =
        (state.directory_watcher.as_mut(), state.watched_dir.take())
    {
        if let Err(error) = watcher.unwatch(&previous) {
            errors.push(format!(
                "Could not stop watching '{}': {error}",
                previous.display()
            ));
        }
    }

    if let Some(watcher) = state.directory_watcher.as_mut() {
        match watcher.watch(directory, RecursiveMode::NonRecursive) {
            Ok(()) => state.watched_dir = Some(directory.to_path_buf()),
            Err(error) => errors.push(format!(
                "Could not watch '{}': {error}",
                directory.display()
            )),
        }
    }

    (!errors.is_empty()).then(|| errors.join("; "))
}

fn create_directory_watcher(
    changed: Arc<AtomicBool>,
    watch_error: Arc<Mutex<Option<String>>>,
) -> notify::Result<RecommendedWatcher> {
    notify::recommended_watcher(move |result: notify::Result<notify::Event>| match result {
        Ok(_) => changed.store(true, Ordering::Release),
        Err(error) => {
            if let Ok(mut slot) = watch_error.lock() {
                *slot = Some(error.to_string());
            } else {
                eprintln!("[Flowork file manager] Directory watch error state is unavailable");
            }
        }
    })
}

fn reload_directory(ui: &MainWindow, state: &mut FileManagerState, target_dir: PathBuf) {
    ui.set_fm_loading(true);
    state.favorites = load_favorites(&state.config_root);
    state.tag_map = load_tags(&state.config_root);

    match list_directory_filtered(
        &target_dir,
        &state.folder_search,
        state.show_hidden,
        state.sort_field,
        state.sort_asc,
        state.active_tag_filter.as_deref(),
        &state.tag_map,
    ) {
        Ok((canonical, entries)) => {
            let watch_error = watch_directory(state, &canonical);
            let dir_changed = canonical != state.current_dir;
            state.current_dir = canonical.clone();
            state.entries = entries;
            if dir_changed {
                state.selected_paths.clear();
                state.anchor_index = None;
            } else {
                state
                    .selected_paths
                    .retain(|p| state.entries.iter().any(|e| &e.full_path == p));
            }

            let folder_name = canonical
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "/".to_string());
            ui.set_current_dir(SharedString::from(canonical.to_string_lossy().as_ref()));
            ui.set_current_folder_name(SharedString::from(folder_name.as_str()));
            ui.set_agent_workspace_label(SharedString::from(folder_name));

            let crumbs: Vec<BreadcrumbItem> = build_breadcrumbs(&canonical)
                .into_iter()
                .map(|b| BreadcrumbItem {
                    label: SharedString::from(b.label),
                    path: SharedString::from(b.path.to_string_lossy().as_ref()),
                })
                .collect();
            ui.set_breadcrumbs(ModelRc::new(VecModel::from(crumbs)));
            ui.set_view_mode(SharedString::from(state.view_mode.as_str()));
            ui.set_show_hidden(state.show_hidden);
            ui.set_active_tag_filter(SharedString::from(
                state.active_tag_filter.as_deref().unwrap_or(""),
            ));
            ui.set_terminal_available(state.caps.preferred_terminal.is_some());
            ui.set_file_error_message(SharedString::default());
            if let Some(error) = watch_error {
                eprintln!("[Flowork file manager] {error}");
                ui.set_file_error_message(SharedString::from(error));
            }
        }
        Err(err) => {
            ui.set_file_error_message(SharedString::from(err));
        }
    }

    sync_sidebar_ui(ui, state);
    sync_selection_and_preview_ui(ui, state);
    ui.set_fm_loading(false);
}

fn open_item_menu_at(ui: &MainWindow, state: &mut FileManagerState, x: f32, y: f32) {
    let selected_entries: Vec<&FsEntry> = state
        .entries
        .iter()
        .filter(|e| state.selected_paths.contains(&e.full_path))
        .collect();

    let is_fav = selected_entries.len() == 1
        && state
            .favorites
            .iter()
            .any(|f| f.path == selected_entries[0].full_path);

    let items = build_item_context_menu(
        &selected_entries,
        state.clipboard.is_some(),
        is_fav,
        &state.caps,
    );
    let first_enabled = items.iter().position(|m| m.enabled).unwrap_or(0);

    state.context_menu = MenuContextState {
        open: true,
        kind: ContextMenuKind::Item,
        items,
        active_index: first_enabled,
        submenu_open: false,
        submenu_title: String::new(),
        submenu_items: Vec::new(),
    };
    ui.set_context_menu_x(x);
    ui.set_context_menu_y(y);
    sync_context_menu_ui(ui, state);
}

fn open_empty_menu_at(ui: &MainWindow, state: &mut FileManagerState, x: f32, y: f32) {
    let items = build_empty_area_context_menu(
        state.clipboard.is_some(),
        state.sort_field,
        state.view_mode,
        state.show_hidden,
        &state.caps,
    );
    let first_enabled = items.iter().position(|m| m.enabled).unwrap_or(0);

    state.context_menu = MenuContextState {
        open: true,
        kind: ContextMenuKind::EmptyArea,
        items,
        active_index: first_enabled,
        submenu_open: false,
        submenu_title: String::new(),
        submenu_items: Vec::new(),
    };
    ui.set_context_menu_x(x);
    ui.set_context_menu_y(y);
    sync_context_menu_ui(ui, state);
}

fn close_context_menu(ui: &MainWindow, state: &mut FileManagerState) {
    state.context_menu.open = false;
    state.context_menu.submenu_open = false;
    sync_context_menu_ui(ui, state);
}

fn trigger_paste(ui: &MainWindow, state: &mut FileManagerState, policy: ConflictPolicy) {
    let Some(clipboard) = state.clipboard.clone() else {
        ui.set_file_error_message(SharedString::from("Internal clipboard is empty."));
        return;
    };
    let target_dir = state.current_dir.clone();
    match paste_entries(&clipboard, &target_dir, policy) {
        Ok(PasteOutcome::Conflict { conflicting_names }) => {
            ui.set_conflict_summary(SharedString::from(conflicting_names.join(", ")));
            ui.set_conflict_dialog_open(true);
        }
        Ok(PasteOutcome::Completed(paths)) => {
            ui.set_conflict_dialog_open(false);
            if clipboard.mode == ClipboardMode::Cut {
                state.clipboard = None;
            }
            ui.set_file_error_message(SharedString::default());
            ui.set_file_info_message(SharedString::from(format!(
                "Pasted {} item(s)",
                paths.len()
            )));
            reload_directory(ui, state, target_dir);
        }
        Err(err) => {
            ui.set_conflict_dialog_open(false);
            ui.set_file_error_message(SharedString::from(err));
        }
    }
}

fn request_permanent_delete_for_selection(ui: &MainWindow, state: &mut FileManagerState) {
    let targets: Vec<(String, PathBuf)> = state
        .entries
        .iter()
        .filter(|e| state.selected_paths.contains(&e.full_path))
        .map(|e| (e.name.clone(), e.full_path.clone()))
        .collect();

    if targets.is_empty() {
        return;
    }

    state.pending_delete.request(targets);
    ui.set_delete_target_name(SharedString::from(state.pending_delete.summary_label()));
    ui.set_delete_confirm_open(true);
}

fn request_trash_for_selection(ui: &MainWindow, state: &mut FileManagerState) {
    if state.selected_paths.is_empty() {
        return;
    }
    match move_to_trash(&state.selected_paths, &state.caps) {
        Ok(n) => {
            ui.set_file_error_message(SharedString::default());
            ui.set_file_info_message(SharedString::from(format!(
                "Moved {} item(s) to Trash via gio",
                n
            )));
            let dir = state.current_dir.clone();
            reload_directory(ui, state, dir);
        }
        Err(err) => {
            ui.set_file_error_message(SharedString::from(err));
        }
    }
}

fn open_rename_for_selection(ui: &MainWindow, state: &mut FileManagerState) {
    if state.selected_paths.len() != 1 {
        return;
    }
    let Some(entry) = state
        .entries
        .iter()
        .find(|e| e.full_path == state.selected_paths[0])
    else {
        return;
    };
    state.pending_rename_target = Some(entry.full_path.clone());
    ui.set_rename_name_input(SharedString::from(entry.name.as_str()));
    ui.set_rename_dialog_open(true);
}

fn execute_context_action(ui: &MainWindow, state: &mut FileManagerState, action_id: &str) {
    match action_id {
        "submenu_open_with" => {
            state.context_menu.submenu_open = true;
            state.context_menu.submenu_title = "Open With".to_string();
            state.context_menu.submenu_items = build_open_with_submenu(&state.caps);
            sync_context_menu_ui(ui, state);
            return;
        }
        "submenu_tags" => {
            state.context_menu.submenu_open = true;
            state.context_menu.submenu_title = "Tags".to_string();
            state.context_menu.submenu_items =
                build_tags_submenu(&state.selected_paths, &state.tag_map);
            sync_context_menu_ui(ui, state);
            return;
        }
        _ => {}
    }

    close_context_menu(ui, state);

    if let Some(program) = action_id.strip_prefix("open_with:") {
        if let Some(path) = state.selected_paths.first() {
            match open_with_program(path, program) {
                Ok(msg) => ui.set_file_info_message(SharedString::from(msg)),
                Err(err) => ui.set_file_error_message(SharedString::from(err)),
            }
        }
        return;
    }

    if let Some(payload) = action_id.strip_prefix("tag_toggle:") {
        if let Some((tag, color)) = payload.split_once('|') {
            match toggle_tag(&state.config_root, &state.selected_paths, tag, color) {
                Ok(()) => {
                    ui.set_file_info_message(SharedString::from(format!("Updated tag {}", tag)));
                    let dir = state.current_dir.clone();
                    reload_directory(ui, state, dir);
                }
                Err(err) => ui.set_file_error_message(SharedString::from(err)),
            }
        }
        return;
    }

    match action_id {
        "tag_clear" => match clear_tags(&state.config_root, &state.selected_paths) {
            Ok(()) => {
                ui.set_file_info_message(SharedString::from("Cleared tags on selection"));
                let dir = state.current_dir.clone();
                reload_directory(ui, state, dir);
            }
            Err(err) => ui.set_file_error_message(SharedString::from(err)),
        },
        "open" | "open_folder" => {
            if let Some(path) = state.selected_paths.first().cloned() {
                if let Some(entry) = state.entries.iter().find(|e| e.full_path == path).cloned() {
                    if entry.is_dir {
                        reload_directory(ui, state, entry.full_path);
                    } else {
                        match open_with_default_app(&entry.full_path, &state.caps) {
                            Ok(msg) => ui.set_file_info_message(SharedString::from(msg)),
                            Err(err) => ui.set_file_error_message(SharedString::from(err)),
                        }
                    }
                }
            }
        }
        "open_in_editor" => {
            if let Some(path) = state.selected_paths.first() {
                if let Some((_, bin)) = &state.caps.preferred_editor {
                    match open_with_program(path, bin) {
                        Ok(msg) => ui.set_file_info_message(SharedString::from(msg)),
                        Err(err) => ui.set_file_error_message(SharedString::from(err)),
                    }
                } else {
                    ui.set_file_error_message(SharedString::from(
                        "No supported editor found in PATH.",
                    ));
                }
            }
        }
        "cut" => {
            if !state.selected_paths.is_empty() {
                state.clipboard = Some(ClipboardPayload {
                    source_paths: state.selected_paths.clone(),
                    mode: ClipboardMode::Cut,
                });
                ui.set_file_info_message(SharedString::from(format!(
                    "Cut {} item(s) to internal clipboard",
                    state.selected_paths.len()
                )));
                sync_selection_and_preview_ui(ui, state);
            }
        }
        "copy" => {
            if !state.selected_paths.is_empty() {
                state.clipboard = Some(ClipboardPayload {
                    source_paths: state.selected_paths.clone(),
                    mode: ClipboardMode::Copy,
                });
                ui.set_file_info_message(SharedString::from(format!(
                    "Copied {} item(s) to internal clipboard",
                    state.selected_paths.len()
                )));
                sync_selection_and_preview_ui(ui, state);
            }
        }
        "paste" => trigger_paste(ui, state, ConflictPolicy::Ask),
        "duplicate" => match duplicate_entries(&state.selected_paths) {
            Ok(created) => {
                ui.set_file_info_message(SharedString::from(format!(
                    "Duplicated {} item(s)",
                    created.len()
                )));
                let dir = state.current_dir.clone();
                reload_directory(ui, state, dir);
            }
            Err(err) => ui.set_file_error_message(SharedString::from(err)),
        },
        "rename" => open_rename_for_selection(ui, state),
        "create_link" => {
            if let Some(path) = state.selected_paths.first() {
                match create_symlink_for(path) {
                    Ok(link) => {
                        ui.set_file_info_message(SharedString::from(format!(
                            "Created symlink '{}'",
                            link.file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default()
                        )));
                        let dir = state.current_dir.clone();
                        reload_directory(ui, state, dir);
                    }
                    Err(err) => ui.set_file_error_message(SharedString::from(err)),
                }
            }
        }
        "copy_path" => {
            if let Some(path) = state.selected_paths.first() {
                match copy_path_to_clipboard(path) {
                    Ok(msg) => ui.set_file_info_message(SharedString::from(msg)),
                    Err(err) => ui.set_file_error_message(SharedString::from(err)),
                }
            }
        }
        "move_to_trash" => request_trash_for_selection(ui, state),
        "delete_permanently" => request_permanent_delete_for_selection(ui, state),
        "compress" => {
            let dir = state.current_dir.clone();
            match compress_entries_tar_gz(&state.selected_paths, &dir, &state.caps) {
                Ok(archive) => {
                    ui.set_file_info_message(SharedString::from(format!(
                        "Created archive '{}'",
                        archive
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    )));
                    reload_directory(ui, state, dir);
                }
                Err(err) => ui.set_file_error_message(SharedString::from(err)),
            }
        }
        "extract_here" => {
            if let Some(path) = state.selected_paths.first().cloned() {
                let dir = state.current_dir.clone();
                match extract_archive_here(&path, &dir, &state.caps) {
                    Ok(out_dir) => {
                        ui.set_file_info_message(SharedString::from(format!(
                            "Extracted to '{}'",
                            out_dir
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default()
                        )));
                        reload_directory(ui, state, dir);
                    }
                    Err(err) => ui.set_file_error_message(SharedString::from(err)),
                }
            }
        }
        "toggle_favorite" => {
            if let Some(path) = state.selected_paths.first().cloned() {
                match toggle_favorite(&state.config_root, &path) {
                    Ok(added) => {
                        ui.set_file_info_message(SharedString::from(if added {
                            "Added to Favorites"
                        } else {
                            "Removed from Favorites"
                        }));
                        let dir = state.current_dir.clone();
                        reload_directory(ui, state, dir);
                    }
                    Err(err) => ui.set_file_error_message(SharedString::from(err)),
                }
            }
        }
        "properties" | "folder_properties" => {
            ui.set_properties_dialog_open(true);
        }
        "new_folder" => {
            ui.set_new_folder_name_input(SharedString::from("New Folder"));
            ui.set_new_folder_dialog_open(true);
        }
        "select_all" => {
            state.selected_paths = state.entries.iter().map(|e| e.full_path.clone()).collect();
            sync_selection_and_preview_ui(ui, state);
        }
        "refresh" => {
            let dir = state.current_dir.clone();
            reload_directory(ui, state, dir);
        }
        "sort_name" | "sort_type" | "sort_size" | "sort_modified" => {
            let next_field = SortField::from_str(action_id.trim_start_matches("sort_"));
            if state.sort_field == next_field {
                state.sort_asc = !state.sort_asc;
            } else {
                state.sort_field = next_field;
                state.sort_asc = true;
            }
            let dir = state.current_dir.clone();
            reload_directory(ui, state, dir);
        }
        "view_grid" | "view_list" | "view_spatial" => {
            state.view_mode = ViewMode::from_str(action_id.trim_start_matches("view_"));
            ui.set_view_mode(SharedString::from(state.view_mode.as_str()));
        }
        "toggle_hidden" => {
            state.show_hidden = !state.show_hidden;
            let dir = state.current_dir.clone();
            reload_directory(ui, state, dir);
        }
        "open_terminal" => match open_terminal_in_dir(&state.current_dir, &state.caps) {
            Ok(msg) => ui.set_file_info_message(SharedString::from(msg)),
            Err(err) => ui.set_file_error_message(SharedString::from(err)),
        },
        _ => {}
    }
}

fn kernel_cmdline_has_live_boot(cmdline: &str) -> bool {
    cmdline
        .split_ascii_whitespace()
        .any(|argument| argument == "boot=live")
}

fn live_install_available() -> bool {
    match fs::read_to_string("/proc/cmdline") {
        Ok(cmdline) => kernel_cmdline_has_live_boot(&cmdline),
        Err(error) => {
            eprintln!("[Flowork installer] Could not inspect the kernel command line: {error}");
            false
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    ui.set_live_install_available(live_install_available());
    let header = HeaderWindow::new()?;
    let mut system_service_bridge = match SystemServiceBridge::start() {
        Ok(bridge) => Some(bridge),
        Err(error) => {
            eprintln!("[Flowork services] Could not start D-Bus bridge: {error}");
            let mut status = ui.get_system_status();
            status.service_bridge_label =
                SharedString::from(format!("runtime unavailable ({error})"));
            ui.set_system_status(status);
            None
        }
    };
    let mut service_events = system_service_bridge
        .as_mut()
        .and_then(SystemServiceBridge::take_events);
    let service_commands = system_service_bridge
        .as_ref()
        .map(SystemServiceBridge::command_sender);
    let mut task_manager_worker = match TaskManagerWorker::start() {
        Ok(worker) => Some(worker),
        Err(error) => {
            eprintln!("[Flowork task manager] {error}");
            ui.set_task_manager_error(SharedString::from(error));
            None
        }
    };
    let task_manager_commands = task_manager_worker
        .as_ref()
        .map(|worker| worker.commands.clone());

    {
        let ui_weak = ui.as_weak();
        ui.on_install_system(move || {
            let worker_ui_weak = ui_weak.clone();
            let spawn_result = thread::Builder::new()
                .name("flowork-live-installer".to_string())
                .spawn(move || {
                    let result = Command::new("sudo")
                        .args(["-n", "/usr/local/sbin/flowork-install-system"])
                        .output();
                    let update_ui = move || {
                        let Some(ui) = worker_ui_weak.upgrade() else {
                            return;
                        };
                        ui.set_installer_launching(false);
                        match result {
                            Ok(output) if output.status.success() => {}
                            Ok(output) => {
                                let details = String::from_utf8_lossy(&output.stderr)
                                    .trim()
                                    .chars()
                                    .take(1000)
                                    .collect::<String>();
                                let message = if details.is_empty() {
                                    format!(
                                        "The installer exited with status {}.",
                                        output.status
                                    )
                                } else {
                                    format!("The installer could not start: {details}")
                                };
                                eprintln!("[Flowork installer] {message}");
                                ui.set_workflow_error_title(SharedString::from(
                                    "Installer unavailable",
                                ));
                                ui.set_workflow_error_message(SharedString::from(message));
                                ui.set_workflow_error_open(true);
                            }
                            Err(error) => {
                                let message = format!("Could not start the installer: {error}");
                                eprintln!("[Flowork installer] {message}");
                                ui.set_workflow_error_title(SharedString::from(
                                    "Installer unavailable",
                                ));
                                ui.set_workflow_error_message(SharedString::from(message));
                                ui.set_workflow_error_open(true);
                            }
                        }
                    };
                    if let Err(error) = slint::invoke_from_event_loop(update_ui) {
                        eprintln!("[Flowork installer] Could not update installer status: {error}");
                    }
                });
            if let Err(error) = spawn_result {
                let message = format!("Could not start the installer worker: {error}");
                eprintln!("[Flowork installer] {message}");
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_installer_launching(false);
                    ui.set_workflow_error_title(SharedString::from("Installer unavailable"));
                    ui.set_workflow_error_message(SharedString::from(message));
                    ui.set_workflow_error_open(true);
                }
            }
        });
    }

    header
        .window()
        .set_position(slint::PhysicalPosition::new(0, 0));
    header
        .window()
        .set_size(slint::PhysicalSize::new(2560, 110));

    let catalog = load_application_catalog();
    let launcher_state = Rc::new(RefCell::new(LauncherState {
        filtered: catalog.clone(),
        catalog,
        query: String::new(),
        category: "All Apps".to_string(),
    }));

    let cfg = config_dir();
    let initial_dir = home_directory();
    let mut agent_controller = AgentController::load(cfg.clone());
    agent_controller.open_chat();
    let agent_state = Rc::new(RefCell::new(agent_controller));
    let directory_changed = Arc::new(AtomicBool::new(false));
    let directory_watch_error = Arc::new(Mutex::new(None));
    let directory_watcher = match create_directory_watcher(
        Arc::clone(&directory_changed),
        Arc::clone(&directory_watch_error),
    ) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            if let Ok(mut slot) = directory_watch_error.lock() {
                *slot = Some(format!("Could not initialize directory watcher: {error}"));
            }
            None
        }
    };
    let fm_state = Rc::new(RefCell::new(FileManagerState {
        caps: ToolCapabilities::detect(),
        places: default_places(),
        storage: read_local_storage(),
        favorites: load_favorites(&cfg),
        tag_map: load_tags(&cfg),
        config_root: cfg,
        current_dir: initial_dir.clone(),
        entries: Vec::new(),
        selected_paths: Vec::new(),
        anchor_index: None,
        folder_search: String::new(),
        selection_extensions: None,
        view_mode: ViewMode::Grid,
        sort_field: SortField::Name,
        sort_asc: true,
        show_hidden: false,
        active_tag_filter: None,
        clipboard: None,
        pending_delete: PendingDeleteState::default(),
        pending_rename_target: None,
        context_menu: MenuContextState::default(),
        directory_watcher,
        watched_dir: None,
        directory_changed,
        directory_watch_error,
    }));
    let pending_workflow_input = Rc::new(RefCell::new(None::<(i32, WorkflowInputSpec)>));
    let task_manager_ui_state = Rc::new(RefCell::new(TaskManagerUiState {
        query: String::new(),
        sort_by: ProcessSort::Cpu,
        descending: true,
        snapshot: None,
    }));
    let (workflow_error_sender, workflow_error_receiver) = mpsc::channel();

    let running_apps_refreshing = Arc::new(AtomicBool::new(false));
    refresh_running_apps_async(
        ui.as_weak(),
        header.as_weak(),
        Arc::clone(&running_apps_refreshing),
    );
    sync_launcher_ui(&ui, &mut launcher_state.borrow_mut());
    reload_directory(&ui, &mut fm_state.borrow_mut(), initial_dir);
    sync_agent_ui(&ui, &agent_state.borrow(), &fm_state.borrow());
    let (agent_turn_sender, agent_turn_receiver) = mpsc::channel();
    match voice_mode_flag_path() {
        Ok(flag_path) => ui.set_agent_voice_enabled(flag_path.is_file()),
        Err(error) => {
            agent_state.borrow_mut().notice_message = error;
            sync_agent_ui(&ui, &agent_state.borrow(), &fm_state.borrow());
        }
    }
    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        let pending = Rc::clone(&pending_workflow_input);
        let error_sender = workflow_error_sender.clone();
        ui.on_run_spatial_workflow(move |workflow_id| {
            if let Some(spec) = workflow_input_spec(workflow_id) {
                if let Some(ui) = ui_weak.upgrade() {
                    *pending.borrow_mut() = Some((workflow_id, spec));
                    ui.set_file_browser_open(true);
                    ui.set_workflow_picker_title(SharedString::from(spec.title));
                    ui.set_workflow_picker_minimum_files(spec.minimum_selected_files as i32);
                    ui.set_workflow_picker_text_hint(SharedString::from(spec.text_hint));
                    ui.set_workflow_picker_text_required(spec.text_required);
                    ui.set_workflow_picker_text(SharedString::default());
                    ui.set_workflow_picker_mode(true);
                    ui.set_agent_attachment_picker_open(false);
                    ui.set_file_error_message(SharedString::default());
                    ui.set_file_info_message(SharedString::from(spec.filter));

                    let mut fs = fm.borrow_mut();
                    fs.selected_paths.clear();
                    fs.anchor_index = None;
                    fs.folder_search.clear();
                    fs.active_tag_filter = None;
                    fs.selection_extensions = Some(spec.extensions);
                    ui.set_folder_search_query(SharedString::default());
                    let current_dir = fs.current_dir.clone();
                    reload_directory(&ui, &mut fs, current_dir);
                }
            } else {
                run_spatial_workflow(workflow_id, Vec::new(), String::new(), error_sender.clone());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        let pending = Rc::clone(&pending_workflow_input);
        let error_sender = workflow_error_sender.clone();
        ui.on_workflow_file_confirmed(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let Some((workflow_id, _spec)) = *pending.borrow() else {
                    ui.set_file_error_message(SharedString::from("No workflow is awaiting input."));
                    return;
                };
                let selected = fm.borrow().selected_paths.clone();
                let text = ui.get_workflow_picker_text().to_string();
                if let Err(error) = validate_workflow_selection(workflow_id, &selected, &text) {
                    ui.set_file_error_message(SharedString::from(error));
                    return;
                }

                pending.borrow_mut().take();
                {
                    let mut fs = fm.borrow_mut();
                    fs.selection_extensions = None;
                    fs.selected_paths.clear();
                    fs.anchor_index = None;
                }
                ui.set_workflow_picker_mode(false);
                ui.set_file_browser_open(false);
                ui.set_workflow_picker_text(SharedString::default());
                ui.set_file_error_message(SharedString::default());
                ui.set_file_info_message(SharedString::default());
                run_spatial_workflow(workflow_id, selected, text, error_sender.clone());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        let pending = Rc::clone(&pending_workflow_input);
        ui.on_workflow_file_cancelled(move || {
            pending.borrow_mut().take();
            {
                let mut fs = fm.borrow_mut();
                fs.selection_extensions = None;
                fs.selected_paths.clear();
                fs.anchor_index = None;
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_workflow_picker_mode(false);
                ui.set_file_browser_open(false);
                ui.set_workflow_picker_text(SharedString::default());
                ui.set_file_error_message(SharedString::default());
                ui.set_file_info_message(SharedString::default());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_workflow_error_dismissed(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_workflow_error_open(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Rc::clone(&task_manager_ui_state);
        ui.on_task_manager_close(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_task_manager_open(false);
            }
        });
        let ui_weak = ui.as_weak();
        ui.on_task_manager_search_changed(move |query| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let mut state = state.borrow_mut();
            state.query = query.to_string();
            sync_task_process_list(&ui, &state);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Rc::clone(&task_manager_ui_state);
        ui.on_task_manager_sort_selected(move |label| {
            let Some(sort_by) = process_sort_from_label(label.as_str()) else {
                eprintln!("[Flowork task manager] Ignoring unknown sort field: {label}");
                return;
            };
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let mut state = state.borrow_mut();
            if state.sort_by == sort_by {
                state.descending = !state.descending;
            } else {
                state.sort_by = sort_by;
                state.descending = matches!(sort_by, ProcessSort::Cpu | ProcessSort::Memory);
            }
            ui.set_task_manager_sort(SharedString::from(label.as_str()));
            sync_task_process_list(&ui, &state);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let commands = task_manager_commands.clone();
        ui.on_task_manager_end_task(move |pid| {
            let Ok(pid) = u32::try_from(pid) else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_task_manager_error(SharedString::from("Invalid process ID."));
                }
                return;
            };
            let Some(commands) = commands.as_ref() else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_task_manager_error(SharedString::from(
                        "Task Manager worker is unavailable.",
                    ));
                }
                return;
            };
            if let Err(error) = commands.send(TaskManagerCommand::EndTask(pid)) {
                eprintln!("[Flowork task manager] Could not queue SIGTERM: {error}");
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_task_manager_error(SharedString::from(format!(
                        "Could not queue End Task: {error}"
                    )));
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let commands = task_manager_commands.clone();
        ui.on_task_manager_force_kill(move |pid| {
            let Ok(pid) = u32::try_from(pid) else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_task_manager_error(SharedString::from("Invalid process ID."));
                }
                return;
            };
            let Some(commands) = commands.as_ref() else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_task_manager_error(SharedString::from(
                        "Task Manager worker is unavailable.",
                    ));
                }
                return;
            };
            if let Err(error) = commands.send(TaskManagerCommand::ForceKill(pid)) {
                eprintln!("[Flowork task manager] Could not queue SIGKILL: {error}");
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_task_manager_error(SharedString::from(format!(
                        "Could not queue Force Kill: {error}"
                    )));
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_power_action_requested(move |action| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_pending_power_action(action);
                ui.set_power_error_message(SharedString::default());
                ui.set_power_menu_open(false);
                ui.set_power_confirm_open(true);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        header.on_power_action(move |action| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_pending_power_action(action);
                ui.set_power_error_message(SharedString::default());
                ui.set_power_menu_open(false);
                ui.set_power_confirm_open(true);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        let pending = Rc::clone(&pending_workflow_input);
        let ag = Rc::clone(&agent_state);
        header.on_open_themes_folder(move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            {
                let mut pending = pending.borrow_mut();
                let mut fm = fm.borrow_mut();
                let FileManagerState {
                    selection_extensions,
                    selected_paths,
                    anchor_index,
                    folder_search,
                    active_tag_filter,
                    ..
                } = &mut *fm;
                clear_workflow_selection(
                    &mut pending,
                    selection_extensions,
                    selected_paths,
                    anchor_index,
                );
                folder_search.clear();
                *active_tag_filter = None;
            }
            ui.set_workflow_picker_mode(false);
            ui.set_workflow_picker_text(SharedString::default());
            ui.set_workflow_picker_text_hint(SharedString::default());
            ui.set_workflow_picker_text_required(false);
            ui.set_folder_search_query(SharedString::default());
            ui.set_file_error_message(SharedString::default());

            let themes_dir = home_directory().join("Themes");
            if let Err(error) = fs::create_dir_all(&themes_dir) {
                let message = format!(
                    "Cannot open the Themes folder '{}': {error}",
                    themes_dir.display()
                );
                eprintln!("[Flowork themes] {message}");
                ui.set_file_browser_open(true);
                ui.set_file_error_message(SharedString::from(message));
                return;
            }

            {
                let mut agent = ag.borrow_mut();
                agent.close_chat();
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
            ui.set_power_menu_open(false);
            ui.set_status_popover_open(false);
            ui.set_agent_attachment_picker_open(false);
            ui.set_file_browser_open(true);
            ui.set_file_info_message(SharedString::from(
                "Theme folder opened. Theme installer support can be added here later.",
            ));
            reload_directory(&ui, &mut fm.borrow_mut(), themes_dir);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        header.on_overlay_state_changed(move || {
            let header_weak = header_weak.clone();
            let ui_weak = ui_weak.clone();
            if let Err(error) = slint::invoke_from_event_loop(move || {
                let Some(header) = header_weak.upgrade() else {
                    return;
                };
                let power_open = header.get_power_menu_open();
                let status_menu_open =
                    header.get_connection_menu_open() || header.get_volume_menu_open();
                let overlay_open = power_open || status_menu_open;
                let window = header.window();
                let height = if power_open {
                    232
                } else if status_menu_open {
                    244
                } else {
                    110
                };
                window.set_size(slint::PhysicalSize::new(window.size().width, height));
                update_header_menu_region(ui_weak.clone(), overlay_open);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_power_menu_open(power_open);
                }
            }) {
                eprintln!("[Flowork header] Could not defer menu resize: {}", error);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let brightness_commands = service_commands.clone();
        ui.on_set_system_brightness(move |percent| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let mut status = ui.get_system_status();
            if !status.brightness_available {
                status.brightness_control_error =
                    SharedString::from("No backlight device is available.");
                ui.set_system_status(status);
                return;
            }
            let result = brightness_commands
                .as_ref()
                .ok_or_else(|| "System service runtime is unavailable.".to_string())
                .and_then(|commands| {
                    commands.set_brightness(
                        status.brightness_device.as_str(),
                        percent.round().clamp(0.0, 100.0) as u32,
                        status.brightness_maximum.max(0) as u32,
                    )
                });
            if let Err(error) = result {
                status.brightness_control_error = SharedString::from(error);
                ui.set_system_status(status);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let power_commands = service_commands.clone();
        ui.on_power_action_confirmed(move |action| {
            let action = action.to_string();
            let result = power_commands
                .as_ref()
                .ok_or_else(|| "System service runtime is unavailable.".to_string())
                .and_then(|commands| commands.request_power_action(&action));
            if let (Err(error), Some(ui)) = (result, ui_weak.upgrade()) {
                ui.set_power_error_message(SharedString::from(error));
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        ui.on_set_system_volume(move |percent| {
            let percent = percent.round() as i32;
            let completion_ui = ui_weak.clone();
            let completion_header = header_weak.clone();
            run_system_control_async(
                move || set_system_volume(percent),
                move |result| {
                    if let (Some(ui), Some(header)) =
                        (completion_ui.upgrade(), completion_header.upgrade())
                    {
                        sync_volume_status(&ui, &header, result.err());
                    }
                },
            );
        });
    }

    {
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        ui.on_toggle_system_mute(move || {
            let completion_ui = ui_weak.clone();
            let completion_header = header_weak.clone();
            run_system_control_async(toggle_system_mute, move |result| {
                if let (Some(ui), Some(header)) =
                    (completion_ui.upgrade(), completion_header.upgrade())
                {
                    sync_volume_status(&ui, &header, result.err());
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        header.on_toggle_mute(move || {
            let completion_ui = ui_weak.clone();
            let completion_header = header_weak.clone();
            run_system_control_async(toggle_system_mute, move |result| {
                if let (Some(ui), Some(header)) =
                    (completion_ui.upgrade(), completion_header.upgrade())
                {
                    sync_volume_status(&ui, &header, result.err());
                }
            });
        });
    }

    {
        header.on_set_volume({
            let ui_weak = ui.as_weak();
            let header_weak = header.as_weak();
            move |percent| {
                let percent = percent.round() as i32;
                let completion_ui = ui_weak.clone();
                let completion_header = header_weak.clone();
                run_system_control_async(
                    move || set_system_volume(percent),
                    move |result| {
                        if let (Some(ui), Some(header)) =
                            (completion_ui.upgrade(), completion_header.upgrade())
                        {
                            sync_volume_status(&ui, &header, result.err());
                        }
                    },
                );
            }
        });
    }

    let status_refreshing = Arc::new(AtomicBool::new(false));
    header.on_toggle_wifi({
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        let refreshing = Arc::clone(&status_refreshing);
        move || {
            let Some(header) = header_weak.upgrade() else {
                return;
            };
            let enabled = !header.get_wifi_enabled();
            let completion_ui = ui_weak.clone();
            let completion_header = header_weak.clone();
            let completion_refreshing = Arc::clone(&refreshing);
            run_system_control_async(
                move || set_wifi_radio_enabled(enabled),
                move |result| match result {
                    Ok(()) => refresh_system_status_async(
                        completion_ui.clone(),
                        completion_header.clone(),
                        Arc::clone(&completion_refreshing),
                    ),
                    Err(error) => {
                        if let (Some(ui), Some(header)) =
                            (completion_ui.upgrade(), completion_header.upgrade())
                        {
                            let mut status = ui.get_system_status();
                            status.wifi_control_error = SharedString::from(error);
                            ui.set_system_status(status);
                            sync_header_status(&ui, &header);
                        }
                    }
                },
            );
        }
    });

    {
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        header.on_take_screenshot(move || {
            if let Some(header) = header_weak.upgrade() {
                header.set_screenshot_status(SharedString::from("Capturing screenshot..."));
                header.set_screenshot_status_is_error(false);
            }

            let worker_ui_weak = ui_weak.clone();
            let worker_header_weak = header_weak.clone();
            let spawn_result = thread::Builder::new()
                .name("flowork-header-screenshot".to_string())
                .spawn(move || {
                    let result = capture_agent_screenshot();
                    let update_ui = move || match result {
                        Ok(path) => {
                            let message = format!("Screenshot saved to {}", path.display());
                            eprintln!("[Flowork header] {message}");
                            if let Some(header) = worker_header_weak.upgrade() {
                                header.set_screenshot_status(SharedString::from(message.clone()));
                                header.set_screenshot_status_is_error(false);
                            }
                            if let Some(ui) = worker_ui_weak.upgrade() {
                                ui.set_launcher_status_is_error(false);
                                ui.set_launcher_status_message(SharedString::from(message));
                            }
                        }
                        Err(error) => {
                            eprintln!("[Flowork header] {error}");
                            if let Some(header) = worker_header_weak.upgrade() {
                                header.set_screenshot_status(SharedString::from(error.clone()));
                                header.set_screenshot_status_is_error(true);
                            }
                            if let Some(ui) = worker_ui_weak.upgrade() {
                                ui.set_launcher_status_is_error(true);
                                ui.set_launcher_status_message(SharedString::from(error));
                            }
                        }
                    };
                    if let Err(error) = slint::invoke_from_event_loop(update_ui) {
                        eprintln!("[Flowork header] Could not update screenshot status: {error}");
                    }
                });
            if let Err(error) = spawn_result {
                let message = format!("Could not start screenshot capture: {error}");
                eprintln!("[Flowork header] {message}");
                if let Some(header) = header_weak.upgrade() {
                    header.set_screenshot_status(SharedString::from(message.clone()));
                    header.set_screenshot_status_is_error(true);
                }
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_launcher_status_is_error(true);
                    ui.set_launcher_status_message(SharedString::from(message));
                }
            }
        });
    }

    refresh_system_status_async(
        ui.as_weak(),
        header.as_weak(),
        Arc::clone(&status_refreshing),
    );

    let status_timer = Timer::default();
    {
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        let refreshing = Arc::clone(&status_refreshing);
        status_timer.start(TimerMode::Repeated, Duration::from_secs(15), move || {
            refresh_system_status_async(
                ui_weak.clone(),
                header_weak.clone(),
                Arc::clone(&refreshing),
            );
        });
    }

    let directory_watch_timer = Timer::default();
    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        let changed = Arc::clone(&fm_state.borrow().directory_changed);
        let watch_error = Arc::clone(&fm_state.borrow().directory_watch_error);
        directory_watch_timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            if ui.get_file_browser_open() {
                if changed.swap(false, Ordering::AcqRel) {
                    let mut state = fm.borrow_mut();
                    let current_dir = state.current_dir.clone();
                    reload_directory(&ui, &mut state, current_dir);
                }
                match watch_error.lock() {
                    Ok(mut error) => {
                        if let Some(error) = error.take() {
                            eprintln!("[Flowork file manager] {error}");
                            ui.set_file_error_message(SharedString::from(error));
                        }
                    }
                    Err(_) => {
                        eprintln!(
                            "[Flowork file manager] Directory watch error state is unavailable"
                        );
                        ui.set_file_error_message(SharedString::from(
                            "Directory watcher error state is unavailable.",
                        ));
                    }
                }
            }
        });
    }

    let service_status_timer = Timer::default();
    if let (Some(events), Some(commands)) = (service_events.take(), service_commands) {
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        let refreshing = Arc::clone(&status_refreshing);
        let mut last_refresh = Instant::now();
        let mut event_channel_disconnected = false;
        service_status_timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
            if event_channel_disconnected {
                return;
            }
            loop {
                match events.try_recv() {
                    Ok(ServiceEvent::BusStatus(status)) => {
                        if let Some(ui) = ui_weak.upgrade() {
                            apply_bus_status(&ui, status);
                        }
                    }
                    Ok(ServiceEvent::PowerActionFinished(Ok(()))) => {
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_power_confirm_open(false);
                            ui.set_power_error_message(SharedString::default());
                            ui.set_pending_power_action(SharedString::default());
                        }
                    }
                    Ok(ServiceEvent::PowerActionFinished(Err(error))) => {
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_power_error_message(SharedString::from(error));
                        }
                    }
                    Ok(ServiceEvent::BrightnessActionFinished(Ok(()))) => {
                        refresh_system_status_async(
                            ui_weak.clone(),
                            header_weak.clone(),
                            Arc::clone(&refreshing),
                        );
                    }
                    Ok(ServiceEvent::BrightnessActionFinished(Err(error))) => {
                        if let Some(ui) = ui_weak.upgrade() {
                            let mut status = ui.get_system_status();
                            status.brightness_control_error = SharedString::from(error);
                            ui.set_system_status(status);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        event_channel_disconnected = true;
                        if let Some(ui) = ui_weak.upgrade() {
                            let mut status = ui.get_system_status();
                            status.service_bridge_label = SharedString::from("runtime stopped");
                            ui.set_system_status(status);
                        }
                        break;
                    }
                }
            }
            if last_refresh.elapsed() >= Duration::from_secs(15) {
                request_bus_status_refresh(&commands);
                last_refresh = Instant::now();
            }
        });
    }

    let running_apps_timer = Timer::default();
    {
        let ui_weak = ui.as_weak();
        let header_weak = header.as_weak();
        let refreshing = Arc::clone(&running_apps_refreshing);
        running_apps_timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
            refresh_running_apps_async(
                ui_weak.clone(),
                header_weak.clone(),
                Arc::clone(&refreshing),
            );
        });
    }

    let task_manager_timer = Timer::default();
    if let Some(worker) = task_manager_worker.take() {
        let ui_weak = ui.as_weak();
        let state = Rc::clone(&task_manager_ui_state);
        let commands = worker.commands;
        let events = worker.events;
        let mut sample_pending = false;
        let mut worker_disconnected = false;
        let mut last_sample_request = Instant::now() - Duration::from_secs(2);
        task_manager_timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            if !worker_disconnected {
                loop {
                    match events.try_recv() {
                        Ok(TaskManagerEvent::Sample(Ok(snapshot))) => {
                            sample_pending = false;
                            apply_task_manager_snapshot(&ui, &mut state.borrow_mut(), snapshot);
                        }
                        Ok(TaskManagerEvent::Sample(Err(error))) => {
                            sample_pending = false;
                            eprintln!("[Flowork task manager] {error}");
                            ui.set_task_manager_error(SharedString::from(error));
                        }
                        Ok(TaskManagerEvent::ProcessAction { pid, force, result }) => {
                            match result {
                                Ok(()) => {
                                    ui.set_task_manager_error(SharedString::from(format!(
                                        "{} signal sent to PID {pid}.",
                                        if force { "SIGKILL" } else { "SIGTERM" }
                                    )));
                                }
                                Err(error) => {
                                    eprintln!("[Flowork task manager] {error}");
                                    ui.set_task_manager_error(SharedString::from(error));
                                }
                            }
                        }
                        Ok(TaskManagerEvent::WorkerFailed(error)) => {
                            worker_disconnected = true;
                            eprintln!("[Flowork task manager] {error}");
                            ui.set_task_manager_error(SharedString::from(error));
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            worker_disconnected = true;
                            ui.set_task_manager_error(SharedString::from(
                                "Task Manager worker stopped unexpectedly.",
                            ));
                            break;
                        }
                    }
                }

                if ui.get_task_manager_open()
                    && !sample_pending
                    && last_sample_request.elapsed() >= Duration::from_secs(1)
                {
                    match commands.send(TaskManagerCommand::Sample) {
                        Ok(()) => {
                            sample_pending = true;
                            last_sample_request = Instant::now();
                        }
                        Err(error) => {
                            worker_disconnected = true;
                            eprintln!("[Flowork task manager] Could not request sample: {error}");
                            ui.set_task_manager_error(SharedString::from(format!(
                                "Task Manager worker stopped: {error}"
                            )));
                        }
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_focus_running_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "focus", move || {
                focus_running_window(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_minimize_running_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "minimize", move || {
                minimize_running_window(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_toggle_maximize_running_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "maximize", move || {
                toggle_running_window_maximize(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_toggle_fullscreen_running_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "fullscreen", move || {
                toggle_running_window_fullscreen(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        header.on_focus_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "focus", move || {
                focus_running_window(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        header.on_minimize_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "minimize", move || {
                minimize_running_window(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        header.on_toggle_maximize_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "maximize", move || {
                toggle_running_window_maximize(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        header.on_toggle_fullscreen_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "fullscreen", move || {
                toggle_running_window_fullscreen(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_close_running_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "close", move || {
                close_running_window(&window_id)
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        header.on_close_app(move |window_id| {
            let window_id = window_id.to_string();
            run_window_action_async(ui_weak.clone(), "close", move || {
                close_running_window(&window_id)
            });
        });
    }

    // --- Preserved Launcher Callbacks ---
    {
        let ui_weak = ui.as_weak();
        let state = Rc::clone(&launcher_state);
        ui.on_search_changed(move |query| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut s = state.borrow_mut();
                s.query = query.to_string();
                ui.set_launcher_status_message(SharedString::default());
                ui.set_launcher_status_is_error(false);
                sync_launcher_ui(&ui, &mut s);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Rc::clone(&launcher_state);
        ui.on_category_selected(move |category| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut s = state.borrow_mut();
                s.category = category.to_string();
                ui.set_active_category(category);
                ui.set_launcher_status_message(SharedString::default());
                ui.set_launcher_status_is_error(false);
                sync_launcher_ui(&ui, &mut s);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Rc::clone(&launcher_state);
        let fm = Rc::clone(&fm_state);
        ui.on_launch_app(move |index| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let selected = {
                let s = state.borrow();
                (index >= 0)
                    .then(|| s.filtered.get(index as usize).cloned())
                    .flatten()
            };

            let Some(app) = selected else {
                ui.set_launcher_status_is_error(true);
                ui.set_launcher_status_message(SharedString::from(
                    "No matching application selected.",
                ));
                return;
            };

            match launch_application(&app) {
                Ok(LaunchOutcome::OpenFileBrowser) => {
                    ui.set_launcher_status_message(SharedString::default());
                    ui.set_launcher_status_is_error(false);
                    ui.set_file_browser_open(true);
                    let mut fs = fm.borrow_mut();
                    let dir = fs.current_dir.clone();
                    reload_directory(&ui, &mut fs, dir);
                }
                Ok(LaunchOutcome::Spawned(name)) => {
                    ui.set_launcher_status_is_error(false);
                    ui.set_launcher_status_message(SharedString::from(format!(
                        "Launched {}",
                        name
                    )));
                }
                Err(err) => {
                    ui.set_launcher_status_is_error(true);
                    ui.set_launcher_status_message(SharedString::from(err));
                }
            }
        });
    }

    // --- File Manager Navigation & Filtering ---
    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_navigate_path(move |raw_path| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                close_context_menu(&ui, &mut fs);
                fs.active_tag_filter = None;
                let path = PathBuf::from(raw_path.as_str());
                if path.is_dir() {
                    reload_directory(&ui, &mut fs, path);
                } else if let Some(parent) = path.parent() {
                    reload_directory(&ui, &mut fs, parent.to_path_buf());
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_navigate_up(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                close_context_menu(&ui, &mut fs);
                if let Some(parent) = fs.current_dir.parent().map(Path::to_path_buf) {
                    reload_directory(&ui, &mut fs, parent);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_refresh(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                fs.places = default_places();
                fs.storage = read_local_storage();
                let dir = fs.current_dir.clone();
                reload_directory(&ui, &mut fs, dir);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_search_changed(move |q| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                fs.folder_search = q.to_string();
                let dir = fs.current_dir.clone();
                reload_directory(&ui, &mut fs, dir);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_set_view_mode(move |mode| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                fs.view_mode = ViewMode::from_str(mode.as_str());
                ui.set_view_mode(SharedString::from(fs.view_mode.as_str()));
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_toggle_tag_filter(move |tag| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                let tag_s = tag.to_string();
                if fs.active_tag_filter.as_deref() == Some(tag_s.as_str()) {
                    fs.active_tag_filter = None;
                } else {
                    fs.active_tag_filter = Some(tag_s);
                }
                let dir = fs.current_dir.clone();
                reload_directory(&ui, &mut fs, dir);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_clear_filters(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                fs.active_tag_filter = None;
                fs.folder_search.clear();
                ui.set_folder_search_query(SharedString::default());
                let dir = fs.current_dir.clone();
                reload_directory(&ui, &mut fs, dir);
            }
        });
    }

    // --- Selection, Activation, Right-Click & Keyboard Context Menu ---
    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_item_clicked(move |idx, ctrl, shift| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                close_context_menu(&ui, &mut fs);
                if idx >= 0 {
                    let entries = fs.entries.clone();
                    let mut selected = std::mem::take(&mut fs.selected_paths);
                    let mut anchor = fs.anchor_index;
                    apply_item_click(
                        &entries,
                        &mut selected,
                        &mut anchor,
                        idx as usize,
                        ctrl || ui.get_workflow_picker_mode(),
                        shift,
                    );
                    fs.selected_paths = selected;
                    fs.anchor_index = anchor;
                    sync_selection_and_preview_ui(&ui, &fs);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_file_item_activated(move |idx| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                close_context_menu(&ui, &mut fs);
                if let Some(entry) = (idx >= 0)
                    .then(|| fs.entries.get(idx as usize).cloned())
                    .flatten()
                {
                    if entry.is_dir {
                        reload_directory(&ui, &mut fs, entry.full_path);
                    } else if ui.get_workflow_picker_mode() {
                        fs.selected_paths = vec![entry.full_path];
                        fs.anchor_index = Some(idx as usize);
                        sync_selection_and_preview_ui(&ui, &fs);
                    } else if ui.get_agent_attachment_picker_open() {
                        let mut agent = ag.borrow_mut();
                        agent.attach_path(Some(entry.full_path));
                        agent.notice_message.clear();
                        ui.set_agent_attachment_picker_open(false);
                        ui.set_file_browser_open(false);
                        sync_agent_ui(&ui, &agent, &fs);
                    } else {
                        match open_with_default_app(&entry.full_path, &fs.caps) {
                            Ok(msg) => ui.set_file_info_message(SharedString::from(msg)),
                            Err(err) => ui.set_file_error_message(SharedString::from(err)),
                        }
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_item_right_clicked(move |idx, x, y| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                if idx >= 0 {
                    let entries = fs.entries.clone();
                    let mut selected = std::mem::take(&mut fs.selected_paths);
                    let mut anchor = fs.anchor_index;
                    apply_right_click_selection(&entries, &mut selected, &mut anchor, idx as usize);
                    fs.selected_paths = selected;
                    fs.anchor_index = anchor;
                    sync_selection_and_preview_ui(&ui, &fs);
                    open_item_menu_at(&ui, &mut fs, x, y);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_empty_right_clicked(move |x, y| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                open_empty_menu_at(&ui, &mut fs, x, y);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_open_context_menu_keyboard(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                if fs.selected_paths.is_empty() {
                    open_empty_menu_at(&ui, &mut fs, 260.0, 140.0);
                } else {
                    open_item_menu_at(&ui, &mut fs, 280.0, 160.0);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_context_menu_action(move |action_id| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                execute_context_action(&ui, &mut fs, action_id.as_str());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_context_menu_move(move |delta| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                let next =
                    next_enabled_index(&fs.context_menu.items, fs.context_menu.active_index, delta);
                fs.context_menu.active_index = next;
                ui.set_context_menu_active_index(next as i32);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_close_context_menu(move || {
            if let Some(ui) = ui_weak.upgrade() {
                close_context_menu(&ui, &mut fm.borrow_mut());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_close_context_submenu(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                fs.context_menu.submenu_open = false;
                sync_context_menu_ui(&ui, &fs);
            }
        });
    }

    // --- Modals & File Operations ---
    {
        let ui_weak = ui.as_weak();
        ui.on_file_open_new_folder_dialog(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_new_folder_name_input(SharedString::from("New Folder"));
                ui.set_new_folder_dialog_open(true);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_submit_new_folder(move |name| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                let dir = fs.current_dir.clone();
                match create_new_folder(&dir, name.as_str()) {
                    Ok(_) => {
                        ui.set_new_folder_dialog_open(false);
                        ui.set_file_info_message(SharedString::from(format!(
                            "Created folder '{}'",
                            name
                        )));
                        reload_directory(&ui, &mut fs, dir);
                    }
                    Err(err) => {
                        ui.set_file_error_message(SharedString::from(err));
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_file_cancel_new_folder(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_new_folder_dialog_open(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_open_rename_dialog(move || {
            if let Some(ui) = ui_weak.upgrade() {
                open_rename_for_selection(&ui, &mut fm.borrow_mut());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_submit_rename(move |new_name| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                let Some(target) = fs.pending_rename_target.clone() else {
                    ui.set_rename_dialog_open(false);
                    return;
                };
                match rename_entry(&target, new_name.as_str()) {
                    Ok(renamed) => {
                        fs.pending_rename_target = None;
                        fs.selected_paths = vec![renamed];
                        ui.set_rename_dialog_open(false);
                        ui.set_file_info_message(SharedString::from(format!(
                            "Renamed to '{}'",
                            new_name
                        )));
                        let dir = fs.current_dir.clone();
                        reload_directory(&ui, &mut fs, dir);
                    }
                    Err(err) => {
                        ui.set_file_error_message(SharedString::from(err));
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_cancel_rename(move || {
            if let Some(ui) = ui_weak.upgrade() {
                fm.borrow_mut().pending_rename_target = None;
                ui.set_rename_dialog_open(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_request_trash(move || {
            if let Some(ui) = ui_weak.upgrade() {
                request_trash_for_selection(&ui, &mut fm.borrow_mut());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_request_delete_permanent(move || {
            if let Some(ui) = ui_weak.upgrade() {
                request_permanent_delete_for_selection(&ui, &mut fm.borrow_mut());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_confirm_delete(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                let deleted_paths = fs.pending_delete.target_paths();
                ui.set_delete_confirm_open(false);
                ui.set_delete_target_name(SharedString::default());
                match fs.pending_delete.confirm() {
                    Ok(n) => {
                        if let Some(cb) = &mut fs.clipboard {
                            cb.source_paths.retain(|p| !deleted_paths.contains(p));
                            if cb.source_paths.is_empty() {
                                fs.clipboard = None;
                            }
                        }
                        ui.set_file_error_message(SharedString::default());
                        ui.set_file_info_message(SharedString::from(format!(
                            "Permanently deleted {} item(s)",
                            n
                        )));
                        let dir = fs.current_dir.clone();
                        reload_directory(&ui, &mut fs, dir);
                    }
                    Err(err) => {
                        ui.set_file_error_message(SharedString::from(err));
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_cancel_delete(move || {
            if let Some(ui) = ui_weak.upgrade() {
                fm.borrow_mut().pending_delete.cancel();
                ui.set_delete_confirm_open(false);
                ui.set_delete_target_name(SharedString::default());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_resolve_paste_conflict(move |choice| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                match choice.as_str() {
                    "keep_both" => trigger_paste(&ui, &mut fs, ConflictPolicy::KeepBoth),
                    "overwrite" => trigger_paste(&ui, &mut fs, ConflictPolicy::Overwrite),
                    _ => ui.set_conflict_dialog_open(false),
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_file_open_properties(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_properties_dialog_open(true);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_file_close_properties(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_properties_dialog_open(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_open_terminal(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let fs = fm.borrow();
                match open_terminal_in_dir(&fs.current_dir, &fs.caps) {
                    Ok(msg) => ui.set_file_info_message(SharedString::from(msg)),
                    Err(err) => ui.set_file_error_message(SharedString::from(err)),
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_open_in_editor(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                execute_context_action(&ui, &mut fs, "open_in_editor");
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_run_preview(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let fs = fm.borrow();
                if let Some(path) = fs.selected_paths.first() {
                    if let Some(entry) = fs.entries.iter().find(|e| &e.full_path == path) {
                        match run_safe_preview(entry, &fs.caps) {
                            Ok(msg) => ui.set_file_info_message(SharedString::from(msg)),
                            Err(err) => ui.set_file_error_message(SharedString::from(err)),
                        }
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_copy_selected(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                execute_context_action(&ui, &mut fs, "copy");
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_cut_selected(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                execute_context_action(&ui, &mut fs, "cut");
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_paste(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                trigger_paste(&ui, &mut fs, ConflictPolicy::Ask);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_select_all(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                execute_context_action(&ui, &mut fs, "select_all");
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let fm = Rc::clone(&fm_state);
        ui.on_file_toggle_hidden(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut fs = fm.borrow_mut();
                execute_context_action(&ui, &mut fs, "toggle_hidden");
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_file_clear_error(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_file_error_message(SharedString::default());
            }
        });
    }

    // --- Desktop Agent Callbacks (Collapsed Dock & Expanded Chat) ---
    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_toggle_chat(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                let opened = agent.toggle_chat();
                if opened {
                    ui.set_file_browser_open(false);
                    ui.set_agent_attachment_picker_open(false);
                    ui.set_status_popover_open(false);
                }
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_close_chat(move || {
            if let Some(ui) = ui_weak.upgrade() {
                if ui.get_agent_attachment_picker_open() {
                    ui.set_agent_attachment_picker_open(false);
                    ui.set_file_browser_open(false);
                }
                let mut agent = ag.borrow_mut();
                agent.close_chat();
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        let events = agent_turn_sender.clone();
        ui.on_agent_submit_prompt(move |raw_prompt| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                let fm_ref = fm.borrow();
                match start_agent_turn(
                    &mut agent,
                    raw_prompt.as_str(),
                    &fm_ref.current_dir,
                    ui.get_agent_voice_enabled(),
                    events.clone(),
                ) {
                    Ok(()) => {
                        ui.set_agent_prompt_text(SharedString::default());
                        ui.set_file_browser_open(false);
                        ui.set_status_popover_open(false);
                    }
                    Err(err) => {
                        agent.notice_message = err;
                    }
                }
                sync_agent_ui(&ui, &agent, &fm_ref);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        let events = agent_turn_sender.clone();
        ui.on_agent_run_quick_prompt(move |prompt| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                let fm_ref = fm.borrow();
                if let Err(err) = start_agent_turn(
                    &mut agent,
                    prompt.as_str(),
                    &fm_ref.current_dir,
                    ui.get_agent_voice_enabled(),
                    events.clone(),
                ) {
                    agent.notice_message = err;
                } else {
                    ui.set_agent_prompt_text(SharedString::default());
                    ui.set_file_browser_open(false);
                    ui.set_status_popover_open(false);
                }
                sync_agent_ui(&ui, &agent, &fm_ref);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_select_router_tab(move |tab| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                agent.router_tab = RouterTab::from_str(tab.as_str());
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_new_chat(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                agent.create_new_chat();
                ui.set_file_browser_open(false);
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_select_session(move |session_id| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                agent.select_session(session_id.as_str());
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_delete_session(move |session_id| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                agent.delete_session(session_id.as_str());
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_history_search_changed(move |query| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                agent.history_query = query.to_string();
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_choose_attachment(move || {
            if let Some(ui) = ui_weak.upgrade() {
                if ui.get_agent_attachment_picker_open() {
                    ui.set_agent_attachment_picker_open(false);
                    ui.set_file_browser_open(false);
                    return;
                }

                let agent = ag.borrow_mut();
                let mut fs = fm.borrow_mut();
                ui.set_agent_attachment_picker_open(true);
                ui.set_file_browser_open(true);
                ui.set_file_info_message(SharedString::from(
                    "Double-click a file to attach it to Mr. Flow.".to_string(),
                ));
                ui.set_file_error_message(SharedString::default());
                let current_dir = fs.current_dir.clone();
                reload_directory(&ui, &mut fs, current_dir);
                sync_agent_ui(&ui, &agent, &fs);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_capture_screenshot(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                match capture_agent_screenshot() {
                    Ok(path) => {
                        agent.attach_path(Some(path));
                        agent.notice_message.clear();
                    }
                    Err(error) => {
                        agent.open_chat();
                        agent.notice_message = error;
                    }
                }
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_clear_attachment(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                agent.attach_path(None);
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_copy_code(move |code| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                let fm_ref = fm.borrow();
                agent.notice_message = copy_text_to_system_clipboard(code.as_str());
                sync_agent_ui(&ui, &agent, &fm_ref);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_presentation_close(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_presentation_open(false);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let state = Rc::clone(&launcher_state);
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_launch_connector(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let connector = state
                    .borrow()
                    .catalog
                    .iter()
                    .find(|app| {
                        matches!(
                            app.id.as_str(),
                            "flowork-connector" | "mrflow-connector" | "mrflow-router"
                        )
                    })
                    .cloned();
                let mut agent = ag.borrow_mut();
                agent.notice_message = match connector {
                    Some(app) => match launch_application(&app) {
                        Ok(LaunchOutcome::Spawned(name)) => format!("Launched {}", name),
                        Ok(LaunchOutcome::OpenFileBrowser) => {
                            "Connector launcher resolved to the file browser unexpectedly."
                                .to_string()
                        }
                        Err(error) => error,
                    },
                    None => "MrFlow Connector is missing from the installed application catalog."
                        .to_string(),
                };
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        ui.on_agent_toggle_voice(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut agent = ag.borrow_mut();
                let enabled = !ui.get_agent_voice_enabled();
                match set_voice_mode_enabled(enabled) {
                    Ok(()) => {
                        ui.set_agent_voice_enabled(enabled);
                        agent.notice_message = if enabled {
                            "Voice output enabled; replies remain visible as subtitles.".to_string()
                        } else {
                            "Voice output disabled.".to_string()
                        };
                    }
                    Err(error) => agent.notice_message = error,
                }
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    let agent_turn_timer = Timer::default();
    {
        let ui_weak = ui.as_weak();
        let ag = Rc::clone(&agent_state);
        let fm = Rc::clone(&fm_state);
        agent_turn_timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            for event in agent_turn_receiver.try_iter() {
                let mut agent = ag.borrow_mut();
                match event {
                    AgentTurnEvent::SessionStarted {
                        turn_id,
                        session_id,
                        engine_session_id,
                    } => {
                        if agent.active_turn_id.as_deref() == Some(turn_id.as_str()) {
                            agent.set_engine_session_id(&session_id, engine_session_id);
                        }
                    }
                    AgentTurnEvent::Content {
                        turn_id,
                        session_id,
                        full_text,
                    } => {
                        agent.update_turn_response(&turn_id, &session_id, &full_text, false);
                    }
                    AgentTurnEvent::Presentation {
                        turn_id,
                        session_id,
                        title,
                        content,
                    } => {
                        if agent.active_turn_id.as_deref() == Some(turn_id.as_str())
                            && agent
                                .sessions
                                .iter()
                                .any(|session| session.id == session_id)
                        {
                            ui.set_presentation_title(SharedString::from(title));
                            ui.set_presentation_content(SharedString::from(content));
                            ui.set_presentation_open(true);
                        }
                    }
                    AgentTurnEvent::ToolStarted {
                        turn_id,
                        session_id,
                        tool_name,
                    } => {
                        if agent.active_turn_id.as_deref() == Some(turn_id.as_str())
                            && agent.active_session_id == session_id
                        {
                            agent.append_turn_activity(
                                &turn_id,
                                &session_id,
                                &format!("◉ Running {tool_name}..."),
                            );
                            agent.notice_message = format!("Mr. Flow is running {tool_name}...");
                        }
                    }
                    AgentTurnEvent::ToolFinished {
                        turn_id,
                        session_id,
                        tool_name,
                        succeeded,
                    } => {
                        if agent.active_turn_id.as_deref() == Some(turn_id.as_str())
                            && agent.active_session_id == session_id
                        {
                            let activity = if succeeded {
                                format!("✓ Completed {tool_name}")
                            } else {
                                format!("⚠ Failed {tool_name}")
                            };
                            agent.append_turn_activity(&turn_id, &session_id, &activity);
                            agent.notice_message = "Mr. Flow is working...".to_string();
                        }
                    }
                    AgentTurnEvent::Finished {
                        turn_id,
                        session_id,
                        response,
                    } => {
                        agent.update_turn_response(&turn_id, &session_id, &response, true);
                    }
                    AgentTurnEvent::Failed {
                        turn_id,
                        session_id,
                        message,
                    } => {
                        agent.fail_turn(
                            &turn_id,
                            &session_id,
                            format!("Mr. Flow error: {message}"),
                        );
                    }
                    AgentTurnEvent::VoiceFailed(message) => {
                        agent.open_chat();
                        agent.notice_message = format!("Voice output error: {message}");
                    }
                }
                sync_agent_ui(&ui, &agent, &fm.borrow());
            }
        });
    }

    let workflow_error_timer = Timer::default();
    {
        let ui_weak = ui.as_weak();
        workflow_error_timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            while let Ok((title, message)) = workflow_error_receiver.try_recv() {
                ui.set_workflow_error_title(SharedString::from(title));
                ui.set_workflow_error_message(SharedString::from(message));
                ui.set_workflow_error_open(true);
            }
        });
    }

    update_header_menu_region(ui.as_weak(), false);
    header.show()?;
    let _system_service_bridge = system_service_bridge;
    let _service_status_timer = service_status_timer;
    let _directory_watch_timer = directory_watch_timer;
    ui.run()
}

#[cfg(test)]
mod tests {
    use super::{
        build_spatial_workflow_command, capture_smithay_screenshot_to, clear_workflow_selection,
        create_directory_watcher, extract_presentations, kernel_cmdline_has_live_boot,
        local_file_path_from_uri, parse_mrflow_stream_event, path_has_allowed_extension,
        take_ready_speech_chunks, validate_wayland_screenshot_session, validate_workflow_selection,
        workflow_input_spec, MrFlowStreamEvent, WorkflowInputSpec,
    };
    use notify::{RecursiveMode, Watcher};
    use std::ffi::OsStr;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn command_args(command: &std::process::Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn live_installer_is_exposed_only_for_the_exact_live_boot_argument() {
        assert!(kernel_cmdline_has_live_boot(
            "BOOT_IMAGE=/vmlinuz boot=live components"
        ));
        assert!(!kernel_cmdline_has_live_boot(
            "BOOT_IMAGE=/vmlinuz boot=live-preview"
        ));
        assert!(!kernel_cmdline_has_live_boot("quiet splash"));
    }

    #[cfg(test)]
    mod task_manager_ui_tests {
        use super::super::{
            format_bytes, format_cpu_percent, host_task_manager_sampler, process_sort_from_label,
            to_slint_task_process_model, TaskManagerCommand, TaskManagerEvent, TaskManagerWorker,
        };
        use crate::task_manager::{ProcessInfo, ProcessSort};
        use slint::Model;
        use std::sync::mpsc::RecvTimeoutError;
        use std::time::Duration;

        #[test]
        fn task_manager_formats_metric_labels_with_explicit_unavailable_baseline() {
            assert_eq!(format_bytes(512), "512 B");
            assert_eq!(format_bytes(1_572_864), "1.5 MiB");
            assert_eq!(format_cpu_percent(Some(12.34)), "12.3%");
            assert_eq!(format_cpu_percent(None), "Collecting baseline…");
        }

        #[test]
        fn task_manager_sort_controls_map_only_supported_columns() {
            assert_eq!(process_sort_from_label("PID"), Some(ProcessSort::Pid));
            assert_eq!(process_sort_from_label("Name"), Some(ProcessSort::Name));
            assert_eq!(process_sort_from_label("CPU"), Some(ProcessSort::Cpu));
            assert_eq!(process_sort_from_label("Memory"), Some(ProcessSort::Memory));
            assert_eq!(process_sort_from_label("GPU"), None);
        }

        #[test]
        fn process_snapshot_maps_to_the_native_slint_row_model() {
            let model = to_slint_task_process_model(&[ProcessInfo {
                pid: 42,
                name: "renderer".into(),
                state: 'S',
                cpu_ticks: 100,
                start_time_ticks: 500,
                resident_memory_bytes: 1_572_864,
                cpu_percent: Some(12.34),
            }]);

            assert_eq!(model.row_count(), 1);
            let row = model.row_data(0).expect("mapped process row");
            assert_eq!(row.pid, 42);
            assert_eq!(row.name.as_str(), "renderer");
            assert_eq!(row.cpu.as_str(), "12.3%");
            assert_eq!(row.memory.as_str(), "1.5 MiB");
            assert_eq!(row.state.as_str(), "S");
        }

        #[test]
        fn host_task_manager_sampler_reads_current_linux_metrics() {
            let mut sampler = host_task_manager_sampler().expect("initialize host sampler");
            let snapshot = sampler.sample().expect("read live host metrics");
            assert!(snapshot.memory_usage.is_some());
            assert!(!snapshot.processes.is_empty());
            assert!(snapshot.cpu_usage.is_empty());
        }

        #[test]
        fn task_manager_worker_samples_off_the_ui_thread() {
            let worker = TaskManagerWorker::start().expect("start Task Manager worker");
            worker
                .commands
                .send(TaskManagerCommand::Sample)
                .expect("queue asynchronous sample");
            match worker
                .events
                .recv_timeout(Duration::from_secs(5))
                .expect("receive worker sample")
            {
                TaskManagerEvent::Sample(Ok(snapshot)) => {
                    assert!(snapshot.memory_usage.is_some());
                    assert!(!snapshot.processes.is_empty());
                }
                TaskManagerEvent::Sample(Err(error)) | TaskManagerEvent::WorkerFailed(error) => {
                    panic!("worker sample failed: {error}")
                }
                TaskManagerEvent::ProcessAction { .. } => {
                    panic!("worker returned a process action for a sample request")
                }
            }
        }

        #[test]
        fn task_manager_worker_disconnect_is_reported_by_sample_channel() {
            let worker = TaskManagerWorker::start().expect("start Task Manager worker");
            drop(worker.commands);
            assert!(matches!(
                worker.events.recv_timeout(Duration::from_secs(5)),
                Err(RecvTimeoutError::Disconnected)
            ));
        }
    }

    #[test]
    fn directory_watcher_reports_filesystem_changes() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after Unix epoch")
            .as_nanos();
        let test_dir = std::env::temp_dir().join(format!(
            "flowork-directory-watch-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&test_dir).expect("create isolated directory watcher fixture");
        let changed = Arc::new(AtomicBool::new(false));
        let watch_error = Arc::new(Mutex::new(None));
        let mut watcher = create_directory_watcher(Arc::clone(&changed), Arc::clone(&watch_error))
            .expect("initialize native directory watcher");
        watcher
            .watch(&test_dir, RecursiveMode::NonRecursive)
            .expect("watch isolated fixture directory");
        std::fs::write(test_dir.join("created.txt"), "watch event").expect("create watched file");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !changed.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            thread::sleep(std::time::Duration::from_millis(10));
        }

        drop(watcher);
        std::fs::remove_dir_all(&test_dir).expect("remove isolated directory watcher fixture");
        assert!(
            changed.load(Ordering::Acquire),
            "filesystem create event should reach the watcher callback"
        );
        assert!(watch_error.lock().expect("watch error lock").is_none());
    }

    #[test]
    fn desktop_workflows_map_to_runnable_runtime_commands() {
        let audio = Path::new("/tmp/flowork-workflow-test.wav").to_path_buf();
        let image = Path::new("/tmp/flowork-workflow-test.png").to_path_buf();
        let second_image = Path::new("/tmp/flowork-workflow-test-2.png").to_path_buf();
        let cases = [
            (
                1,
                "/opt/floworkos/bin/flowork-vocal-master",
                vec![audio.display().to_string()],
                vec![audio.clone()],
                "",
            ),
            (
                2,
                "/opt/floworkos/bin/flowork-transformer",
                vec!["split-stem".into(), audio.display().to_string()],
                vec![audio.clone()],
                "",
            ),
            (
                3,
                "/opt/floworkos/bin/flowork-suno-59s",
                vec![audio.display().to_string()],
                vec![audio.clone()],
                "",
            ),
            (
                4,
                "/usr/bin/python3",
                vec![
                    "/opt/floworkos/engine/title_generator/title_generator.py".into(),
                    "Test title".into(),
                ],
                vec![],
                "Test title",
            ),
            (
                5,
                "/opt/floworkos/bin/flowork-transformer",
                vec!["remove-bg".into(), image.display().to_string()],
                vec![image.clone()],
                "",
            ),
            (
                6,
                "/opt/floworkos/bin/flowork-suno-cover",
                vec![
                    image.display().to_string(),
                    second_image.display().to_string(),
                    "--title".into(),
                    "Cover title".into(),
                ],
                vec![image.clone(), second_image.clone()],
                "Cover title",
            ),
            (
                8,
                "/opt/floworkos/bin/flowork-track-split",
                vec![audio.display().to_string()],
                vec![audio.clone()],
                "",
            ),
        ];

        for (workflow_id, expected_program, expected_args, inputs, text) in cases {
            let command = build_spatial_workflow_command(workflow_id, &inputs, text)
                .expect("workflow command should be configured");
            assert_eq!(command.get_program().to_string_lossy(), expected_program);
            assert_eq!(command_args(&command), expected_args);
        }

        let installed_renderer = Path::new("/opt/floworkos/bin/flowork-render-4k");
        let source_renderer =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../flowork-runtime/bin/flowork-render-4k");
        let renderer_path = if installed_renderer.is_file() {
            installed_renderer.to_path_buf()
        } else {
            source_renderer
        };
        let command = build_spatial_workflow_command(
            7,
            &[audio.clone(), image.clone(), second_image.clone()],
            "",
        )
        .expect("4K renderer should be present in runtime or source payload");
        assert_eq!(command.get_program(), renderer_path);
        assert_eq!(
            command_args(&command),
            vec![
                "--audio".into(),
                audio.display().to_string(),
                "--image".into(),
                image.display().to_string(),
                "--image".into(),
                second_image.display().to_string(),
            ]
        );
    }

    #[test]
    fn workflow_inputs_validate_each_menu_contract() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after Unix epoch")
            .as_nanos();
        let test_dir = std::env::temp_dir().join(format!(
            "flowork-workflow-input-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&test_dir).expect("create isolated workflow input directory");
        let audio = test_dir.join("audio.wav");
        let image = test_dir.join("cover.png");
        let second_image = test_dir.join("cover-2.png");
        std::fs::write(&audio, b"audio fixture").expect("create audio fixture");
        std::fs::write(&image, b"image fixture").expect("create image fixture");
        std::fs::write(&second_image, b"second image fixture")
            .expect("create second image fixture");

        let one_audio_workflows = [1, 2, 3, 8];
        for workflow_id in one_audio_workflows {
            assert!(
                validate_workflow_selection(workflow_id, std::slice::from_ref(&audio), "").is_ok()
            );
            assert!(validate_workflow_selection(workflow_id, &[], "").is_err());
        }
        assert!(validate_workflow_selection(4, &[], "My song").is_ok());
        assert!(validate_workflow_selection(4, &[], "  ").is_err());
        assert!(validate_workflow_selection(4, std::slice::from_ref(&audio), "").is_ok());
        assert!(validate_workflow_selection(4, std::slice::from_ref(&audio), "My song").is_err());
        assert!(validate_workflow_selection(5, std::slice::from_ref(&image), "").is_ok());
        assert!(
            validate_workflow_selection(6, &[image.clone(), second_image.clone()], "Cover").is_ok()
        );
        assert!(validate_workflow_selection(6, std::slice::from_ref(&image), "Cover").is_err());
        assert!(
            validate_workflow_selection(6, &[image.clone(), second_image.clone()], "").is_err()
        );
        assert!(validate_workflow_selection(7, &[audio.clone(), image.clone()], "").is_ok());
        assert!(validate_workflow_selection(
            7,
            &[audio.clone(), image.clone(), second_image.clone()],
            ""
        )
        .is_ok());
        assert!(validate_workflow_selection(7, std::slice::from_ref(&audio), "").is_err());
        assert!(validate_workflow_selection(9, &[], "").is_err());
        std::fs::remove_dir_all(&test_dir).expect("remove workflow input fixtures");
    }

    #[test]
    fn workflow_picker_specs_filter_supported_media_extensions() {
        let audio = workflow_input_spec(1).expect("Vocal Master needs an audio picker");
        let stem_split = workflow_input_spec(2).expect("Stem Split needs an audio picker");
        let suno = workflow_input_spec(3).expect("Suno 59s needs an audio picker");
        let track_split = workflow_input_spec(8).expect("Track Split needs an audio picker");
        let image = workflow_input_spec(5).expect("Background Remove needs an image picker");
        let title = workflow_input_spec(4).expect("Title Generator needs text or audio input");
        let cover = workflow_input_spec(6).expect("Suno Cover needs two images and a title");
        let render = workflow_input_spec(7).expect("4K Render needs audio and image inputs");

        assert_eq!(audio.extensions, stem_split.extensions);
        assert_eq!(audio.extensions, suno.extensions);
        assert_eq!(audio.extensions, track_split.extensions);
        assert!(path_has_allowed_extension(
            Path::new("track.MP3"),
            audio.extensions
        ));
        assert!(!path_has_allowed_extension(
            Path::new("cover.png"),
            audio.extensions
        ));
        assert!(path_has_allowed_extension(
            Path::new("cover.JPEG"),
            image.extensions
        ));
        assert!(!path_has_allowed_extension(
            Path::new("track.wav"),
            image.extensions
        ));
        assert!(path_has_allowed_extension(
            Path::new("track.WAV"),
            title.extensions
        ));
        assert!(path_has_allowed_extension(
            Path::new("cover.JPEG"),
            cover.extensions
        ));
        assert!(path_has_allowed_extension(
            Path::new("track.wav"),
            render.extensions
        ));
        assert!(path_has_allowed_extension(
            Path::new("cover.png"),
            render.extensions
        ));
        assert!(workflow_input_spec(99).is_none());

        let missing = Path::new("/no/such/file.wav");
        assert!(super::validate_workflow_input(
            missing,
            WorkflowInputSpec {
                title: "Test",
                filter: "Audio files",
                extensions: audio.extensions,
                minimum_selected_files: 1,
                text_hint: "",
                text_required: false,
            }
        )
        .is_err());
    }

    #[test]
    fn opening_themes_clears_pending_workflow_selection() {
        let spec = workflow_input_spec(1).expect("Vocal Master needs an audio picker");
        let mut pending = Some((1, spec));
        let mut selection_extensions = Some(spec.extensions);
        let mut selected_paths = vec![PathBuf::from("track.wav")];
        let mut anchor_index = Some(0);

        clear_workflow_selection(
            &mut pending,
            &mut selection_extensions,
            &mut selected_paths,
            &mut anchor_index,
        );

        assert!(pending.is_none());
        assert!(selection_extensions.is_none());
        assert!(selected_paths.is_empty());
        assert!(anchor_index.is_none());
    }

    #[test]
    fn voice_chunks_are_emitted_at_sentence_boundaries_and_flush_remainder() {
        let mut pending = "Halo Flow! Apa kabar".to_string();
        assert_eq!(
            take_ready_speech_chunks(&mut pending, false),
            vec!["Halo Flow!"]
        );
        assert_eq!(pending, " Apa kabar");
        assert_eq!(
            take_ready_speech_chunks(&mut pending, true),
            vec!["Apa kabar"]
        );
        assert!(pending.is_empty());
    }

    #[test]
    fn screenshot_requires_a_wayland_session_without_x11_fallback() {
        assert!(validate_wayland_screenshot_session(Some(OsStr::new("wayland-0"))).is_ok());
        assert!(validate_wayland_screenshot_session(Some(OsStr::new(""))).is_err());
        assert!(validate_wayland_screenshot_session(None).is_err());
    }

    #[test]
    fn screenshot_portal_decodes_local_file_uris() {
        assert_eq!(
            local_file_path_from_uri("file:///tmp/Flowork%20screen.png"),
            Ok(PathBuf::from("/tmp/Flowork screen.png"))
        );
    }

    #[test]
    fn screenshot_portal_rejects_remote_or_malformed_file_uris() {
        assert!(local_file_path_from_uri("https://example.invalid/screen.png").is_err());
        assert!(local_file_path_from_uri("file://server/screens/screen.png").is_err());
        assert!(local_file_path_from_uri("file:///tmp/screen%2.png").is_err());
    }

    #[test]
    fn screenshot_uses_smithay_ipc_and_publishes_the_png_payload() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after Unix epoch")
            .as_nanos();
        let test_dir = std::env::temp_dir().join(format!(
            "flowork-screenshot-ipc-test-{}-{unique}",
            std::process::id()
        ));
        let screenshots_dir = test_dir.join("screenshots");
        std::fs::create_dir_all(&test_dir).expect("create isolated screenshot test directory");
        let socket_path = test_dir.join("compositor.sock");
        let source_path = test_dir.join("capture.png");
        let png_bytes = [
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x60, 0x60, 0x60, 0xf8, 0x0f, 0x00, 0x01, 0x04, 0x01, 0x00, 0x5f, 0xe5,
            0xc3, 0x4b, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        std::fs::write(&source_path, png_bytes).expect("write compositor capture fixture");

        let listener = UnixListener::bind(&socket_path).expect("bind compositor IPC test socket");
        let source_path_for_server = source_path.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept screenshot request");
            let mut request = String::new();
            BufReader::new(stream.try_clone().expect("clone screenshot request stream"))
                .read_line(&mut request)
                .expect("read screenshot request");
            assert_eq!(request, "capture\n");

            let response = serde_json::json!({
                "ok": true,
                "path": source_path_for_server,
            });
            writeln!(stream, "{response}").expect("reply with screenshot path");
        });

        let output_path = capture_smithay_screenshot_to(&socket_path, &screenshots_dir)
            .expect("capture and publish screenshot through Smithay IPC");
        server
            .join()
            .expect("screenshot IPC server should complete");

        assert_eq!(std::fs::read(&output_path).unwrap(), png_bytes);
        assert!(!source_path.exists());
        std::fs::remove_dir_all(&test_dir).expect("remove isolated screenshot test directory");
    }

    #[test]
    fn parses_mrflow_stream_events_without_fabricating_content() {
        assert!(matches!(
            parse_mrflow_stream_event(
                r#"{"type":"init","session_id":"engine-session"}"#
            ),
            MrFlowStreamEvent::SessionStarted(session_id) if session_id == "engine-session"
        ));
        assert!(matches!(
            parse_mrflow_stream_event(r#"{"type":"content","content":"Real answer"}"#),
            MrFlowStreamEvent::Content(text) if text == "Real answer"
        ));
        assert!(matches!(
            parse_mrflow_stream_event(r#"{"type":"result","result":"Real answer"}"#),
            MrFlowStreamEvent::Finished(Some(text)) if text == "Real answer"
        ));
        assert!(matches!(
            parse_mrflow_stream_event(r#"{"type":"error","message":"backend unavailable"}"#),
            MrFlowStreamEvent::Failed(message) if message == "backend unavailable"
        ));
        assert!(matches!(
            parse_mrflow_stream_event("ordinary stdout log"),
            MrFlowStreamEvent::Ignore
        ));
    }

    #[test]
    fn parses_tool_activity_without_exposing_private_reasoning_or_output() {
        assert!(matches!(
            parse_mrflow_stream_event(
                r#"{"type":"tool_use","tool_name":"read_file","thought":"private reasoning","parameters":{"path":"/secret"}}"#
            ),
            MrFlowStreamEvent::ToolStarted(name) if name == "read file"
        ));
        assert!(matches!(
            parse_mrflow_stream_event(
                r#"{"type":"tool_result","tool_name":"read_file","status":"failed","output":"private output"}"#
            ),
            MrFlowStreamEvent::ToolFinished { name, succeeded: false } if name == "read file"
        ));
    }

    #[test]
    fn extracts_present_tags_for_the_spatial_presentation_popup() {
        let (visible, presentations) = extract_presentations(
            "Narration\n<present title=\"Quarterly Review\">\n# Results\n| A | B |\n</present>\nDone",
        );
        assert_eq!(visible, "Narration\n\nDone");
        assert_eq!(presentations.len(), 1);
        assert_eq!(presentations[0].title, "Quarterly Review");
        assert_eq!(presentations[0].content, "# Results\n| A | B |");
    }

    #[test]
    fn hides_incomplete_presentation_markup_until_the_popup_can_render_it() {
        let (visible, presentations) =
            extract_presentations("Visible answer\n<present title=\"In progress\">partial");
        assert_eq!(visible, "Visible answer");
        assert!(presentations.is_empty());
    }

    #[test]
    fn extracts_multiple_presentations_and_supports_single_quoted_titles() {
        let (visible, presentations) = extract_presentations(
            "<present title='First'>One</present> answer <present>Two</present>",
        );
        assert_eq!(visible, "answer");
        assert_eq!(presentations.len(), 2);
        assert_eq!(presentations[0].title, "First");
        assert_eq!(presentations[1].title, "Mr. Flow Presentation");
        assert_eq!(presentations[1].content, "Two");
    }
}
