use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppItem {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub program: String,
    pub args: Vec<String>,
    pub is_internal_file_browser: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    OpenFileBrowser,
    Spawned(String),
}

fn is_approved_launcher_app(app: &AppItem) -> bool {
    matches!(
        app.id.as_str(),
        "alacritty"
            | "google-chrome"
            | "code"
            | "mrflow-agent"
            | "mrflow-cli"
            | "mrflow-connector"
            | "9router"
    )
}

fn is_chromium_app(app: &AppItem) -> bool {
    let executable = Path::new(&app.program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&app.program)
        .to_ascii_lowercase();
    executable.contains("chrome")
        || executable.contains("chromium")
        || app.id.to_ascii_lowercase().contains("chrome")
        || app.id.to_ascii_lowercase().contains("chromium")
        || app.name.to_ascii_lowercase().contains("chrome")
        || app.name.to_ascii_lowercase().contains("chromium")
}

fn is_vscode_app(app: &AppItem) -> bool {
    let executable = Path::new(&app.program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&app.program)
        .to_ascii_lowercase();
    matches!(executable.as_str(), "code" | "code-oss" | "codium")
        || app.id.to_ascii_lowercase().contains("visual-studio-code")
        || app.id.to_ascii_lowercase().contains("vscode")
        || matches!(
            app.name.to_ascii_lowercase().as_str(),
            "code" | "visual studio code"
        )
}

fn is_web_browser_alias(app: &AppItem) -> bool {
    let executable = Path::new(&app.program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&app.program);
    executable == "exo-open"
        && app
            .args
            .windows(2)
            .any(|args| args == ["--launch", "WebBrowser"])
}

fn chromium_wayland_args(args: &[String], profile_dir: Option<&Path>) -> Vec<String> {
    let mut nested_args = Vec::with_capacity(args.len() + 3);
    let mut skip_next = false;

    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }

        if arg == "--ozone-platform" || (profile_dir.is_some() && arg == "--user-data-dir") {
            skip_next = true;
        } else if arg.starts_with("--ozone-platform=")
            || (profile_dir.is_some() && arg.starts_with("--user-data-dir="))
        {
            continue;
        } else {
            nested_args.push(arg.clone());
        }
    }

    if let Some(profile_dir) = profile_dir {
        nested_args.push(format!("--user-data-dir={}", profile_dir.display()));
    }
    nested_args.push("--ozone-platform=wayland".into());
    nested_args
}

fn vscode_nested_args(args: &[String], profile_dir: &Path) -> Vec<String> {
    let mut nested_args = Vec::with_capacity(args.len() + 3);
    let mut skip_next = false;

    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }

        if arg == "--user-data-dir" {
            skip_next = true;
        } else if arg == "--reuse-window" || arg.starts_with("--user-data-dir=") {
            continue;
        } else {
            nested_args.push(arg.clone());
        }
    }

    nested_args.push("--new-window".into());
    nested_args.push("--ozone-platform=wayland".into());
    nested_args.push(format!("--user-data-dir={}", profile_dir.display()));
    nested_args
}

fn nested_app_profile_dir(app_kind: &str) -> Result<PathBuf, String> {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| "XDG_RUNTIME_DIR is not set for the nested session.".to_string())?;
    Ok(runtime_dir.join(format!("flowork-nested-{app_kind}-{}", std::process::id())))
}

fn default_browser_application() -> Result<AppItem, String> {
    let mut last_error = None;
    for mime_type in ["x-scheme-handler/https", "x-scheme-handler/http"] {
        let output = Command::new("xdg-mime")
            .args(["query", "default", mime_type])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("Could not query the default browser (xdg-mime): {error}"))?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            last_error = Some(if detail.is_empty() {
                format!("Could not query the default browser for {mime_type}.")
            } else {
                format!("Could not query the default browser for {mime_type}: {detail}")
            });
            continue;
        }

        let desktop_id = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if desktop_id.is_empty() {
            continue;
        }
        let desktop_path = Path::new(&desktop_id);
        if desktop_path.file_name().and_then(|name| name.to_str()) != Some(desktop_id.as_str())
            || desktop_path
                .extension()
                .and_then(|extension| extension.to_str())
                != Some("desktop")
        {
            return Err(format!(
                "The configured default browser ID '{desktop_id}' is invalid."
            ));
        }

        for directory in desktop_entry_dirs() {
            let path = directory.join(desktop_path);
            if path.is_file() {
                return parse_desktop_file(&path).ok_or_else(|| {
                    format!(
                        "The configured default browser entry '{}' is invalid.",
                        path.display()
                    )
                });
            }
        }
        return Err(format!(
            "The configured default browser entry '{desktop_id}' could not be found."
        ));
    }

    Err(last_error
        .unwrap_or_else(|| "No default browser is configured for HTTP or HTTPS links.".to_string()))
}

fn resolve_web_browser_alias(
    app: &AppItem,
    default_browser: Option<AppItem>,
) -> Result<Option<AppItem>, String> {
    if !is_web_browser_alias(app) {
        return Ok(None);
    }

    let browser =
        default_browser.ok_or_else(|| "Could not resolve the Web Browser shortcut.".to_string())?;
    if is_web_browser_alias(&browser) {
        return Err(
            "The configured default browser points back to the Web Browser shortcut.".into(),
        );
    }
    Ok(Some(browser))
}

fn application_command(
    app: &AppItem,
    nested_wayland_display: Option<&str>,
    nested_app_profile: Option<&Path>,
) -> Command {
    let args = if is_chromium_app(app) {
        chromium_wayland_args(&app.args, nested_app_profile)
    } else {
        match nested_app_profile {
            Some(profile_dir) if is_vscode_app(app) => vscode_nested_args(&app.args, profile_dir),
            _ => app.args.clone(),
        }
    };
    let mut command = Command::new(&app.program);
    command.args(&args);
    command
        .env_remove("DISPLAY")
        .env("GDK_BACKEND", "wayland")
        .env_remove("QT_QPA_PLATFORM")
        .env_remove("SDL_VIDEODRIVER");
    if nested_wayland_display.is_some() || is_vscode_app(app) {
        command.env("ELECTRON_OZONE_PLATFORM_HINT", "auto");
    }

    if let Some(socket_name) = nested_wayland_display {
        command.env("WAYLAND_DISPLAY", socket_name);
    }

    command
}

pub fn load_application_catalog() -> Vec<AppItem> {
    load_application_catalog_from(desktop_entry_dirs())
}

fn load_application_catalog_from(directories: impl IntoIterator<Item = PathBuf>) -> Vec<AppItem> {
    let mut apps = Vec::new();
    let mut seen_ids = HashSet::new();

    for dir in directories {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                    continue;
                }
                if let Some(app) = parse_desktop_file(&path) {
                    if is_approved_launcher_app(&app) && seen_ids.insert(app.id.clone()) {
                        apps.push(app);
                    }
                }
            }
        }
    }

    apps.sort_by(|a, b| {
        b.is_internal_file_browser
            .cmp(&a.is_internal_file_browser)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    apps
}

pub fn filter_apps(catalog: &[AppItem], query: &str, category: &str) -> Vec<AppItem> {
    let q = query.trim().to_lowercase();
    let all_categories = category.is_empty() || category.eq_ignore_ascii_case("All Apps");

    catalog
        .iter()
        .filter(|app| {
            let category_match = all_categories || app.category.eq_ignore_ascii_case(category);
            if !category_match {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            app.name.to_lowercase().contains(&q)
                || app.description.to_lowercase().contains(&q)
                || app.category.to_lowercase().contains(&q)
                || app.program.to_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

/// Never passes application commands through a shell (`sh -c`).
pub fn launch_application(app: &AppItem) -> Result<LaunchOutcome, String> {
    if app.is_internal_file_browser {
        return Ok(LaunchOutcome::OpenFileBrowser);
    }

    let default_browser;
    let app = if is_web_browser_alias(app) {
        default_browser = default_browser_application()?;
        resolve_web_browser_alias(app, Some(default_browser.clone()))?
            .ok_or_else(|| "Could not resolve the Web Browser shortcut.".to_string())?
    } else {
        app.clone()
    };

    if app.program.trim().is_empty() {
        return Err(format!(
            "Application '{}' has no executable configured.",
            app.name
        ));
    }

    // Reject shell metacharacters in the executable path/name
    if app
        .program
        .chars()
        .any(|c| matches!(c, ';' | '|' | '&' | '$' | '`' | '\n' | '\r'))
    {
        return Err(format!(
            "Refused to launch '{}': executable contains unsafe characters.",
            app.name
        ));
    }

    let nested_wayland_display = if std::env::var("FLOWORK_NESTED_SHELL").as_deref() == Ok("1") {
        Some(std::env::var("WAYLAND_DISPLAY").map_err(|_| {
            "Nested launcher is enabled, but WAYLAND_DISPLAY is not set.".to_string()
        })?)
    } else {
        None
    };
    let nested_app_profile = if nested_wayland_display.is_some() {
        if is_chromium_app(&app) {
            Some(nested_app_profile_dir("chrome")?)
        } else if is_vscode_app(&app) {
            Some(nested_app_profile_dir("vscode")?)
        } else {
            None
        }
    } else {
        None
    };

    application_command(
        &app,
        nested_wayland_display.as_deref(),
        nested_app_profile.as_deref(),
    )
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::inherit())
    .spawn()
    .map(|_| LaunchOutcome::Spawned(app.name.clone()))
    .map_err(|err| format!("Could not launch '{}' ({}): {}", app.name, app.program, err))
}

fn desktop_entry_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    dirs.push(PathBuf::from("/usr/share/applications"));
    dirs
}

fn parse_desktop_file(path: &Path) -> Option<AppItem> {
    let content = fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;
    let mut name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut exec_raw: Option<String> = None;
    let mut categories_raw: Option<String> = None;
    let mut no_display = false;
    let mut entry_type: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            match key.trim() {
                "Type" => entry_type = Some(value.trim().to_string()),
                "Name" if name.is_none() => name = Some(value.trim().to_string()),
                "Comment" if comment.is_none() => comment = Some(value.trim().to_string()),
                "Exec" if exec_raw.is_none() => exec_raw = Some(value.trim().to_string()),
                "Categories" if categories_raw.is_none() => {
                    categories_raw = Some(value.trim().to_string());
                }
                "NoDisplay" | "Hidden" => {
                    if value.trim().eq_ignore_ascii_case("true") {
                        no_display = true;
                    }
                }
                _ => {}
            }
        }
    }

    if no_display || entry_type.as_deref() != Some("Application") {
        return None;
    }

    let name = name?;
    let (program, args) = parse_exec_tokens(exec_raw.as_deref()?)?;
    let category = map_desktop_category(categories_raw.as_deref().unwrap_or_default());
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&name)
        .to_lowercase();

    Some(AppItem {
        id,
        name,
        category: category.to_string(),
        description: comment.unwrap_or_else(|| format!("Launch {}", program)),
        program,
        args,
        is_internal_file_browser: false,
    })
}

pub fn parse_exec_tokens(exec: &str) -> Option<(String, Vec<String>)> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;

    for ch in exec.chars() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            c if c.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if in_single || in_double {
        return None;
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    // Strip freedesktop field codes (%u, %U, %f, %F, %i, %c, %k, etc.)
    let cleaned: Vec<String> = tokens
        .into_iter()
        .filter(|tok| !(tok.starts_with('%') && tok.len() == 2))
        .collect();

    let mut iter = cleaned.into_iter();
    let program = iter.next()?;
    if program.trim().is_empty() {
        return None;
    }
    let args: Vec<String> = iter.collect();
    Some((program, args))
}

fn map_desktop_category(raw: &str) -> &'static str {
    let lower = raw.to_lowercase();
    if lower.contains("development") || lower.contains("ide") || lower.contains("debugger") {
        "Developer"
    } else if lower.contains("graphics")
        || lower.contains("audiovideo")
        || lower.contains("audio")
        || lower.contains("video")
        || lower.contains("photography")
    {
        "Creative"
    } else if lower.contains("system") || lower.contains("settings") || lower.contains("monitor") {
        "System"
    } else {
        "Tools"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "flowork-launcher-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create isolated launcher fixture");
        path
    }

    fn write_desktop_entry(directory: &Path, id: &str, content: &str) -> PathBuf {
        let path = directory.join(format!("{id}.desktop"));
        fs::write(&path, content).expect("write desktop entry fixture");
        path
    }

    fn desktop_entry(name: &str, exec: &str) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nCategories=Development;IDE;\n"
        )
    }

    #[test]
    fn launcher_allows_only_the_selected_desktop_apps() {
        let approved_ids = [
            "alacritty",
            "google-chrome",
            "code",
            "mrflow-agent",
            "mrflow-cli",
            "mrflow-connector",
            "9router",
        ];
        for id in approved_ids {
            let app = AppItem {
                id: id.into(),
                name: id.into(),
                category: "Tools".into(),
                description: String::new(),
                program: id.into(),
                args: Vec::new(),
                is_internal_file_browser: false,
            };
            assert!(is_approved_launcher_app(&app), "{id} should be visible");
        }

        for id in ["calculator", "blender", "gimp", "inkscape", "terminal-foot"] {
            let app = AppItem {
                id: id.into(),
                name: id.into(),
                category: "Tools".into(),
                description: String::new(),
                program: id.into(),
                args: Vec::new(),
                is_internal_file_browser: false,
            };
            assert!(!is_approved_launcher_app(&app), "{id} must be hidden");
        }
    }

    #[test]
    fn loaded_catalog_excludes_unapproved_installed_applications() {
        let catalog = load_application_catalog();
        assert!(catalog.iter().all(is_approved_launcher_app));
        let actual: HashSet<_> = catalog.iter().map(|app| app.id.as_str()).collect();
        let expected = HashSet::from([
            "alacritty",
            "google-chrome",
            "code",
            "mrflow-agent",
            "mrflow-cli",
            "mrflow-connector",
            "9router",
        ]);
        assert_eq!(actual, expected);
    }

    #[test]
    fn parses_desktop_exec_without_field_codes() {
        let parsed = parse_exec_tokens("/usr/bin/code --new-window %F").expect("should parse");
        assert_eq!(parsed.0, "/usr/bin/code");
        assert_eq!(parsed.1, vec!["--new-window"]);
    }

    #[test]
    fn parses_desktop_entry_fields_and_category_from_the_entry_group() {
        let root = temp_dir("desktop-fields");
        let path = write_desktop_entry(
            &root,
            "code",
            "[Desktop Action NewWindow]\nName=Wrong\nExec=wrong\n\
             [Desktop Entry]\nType=Application\nName=Code Editor\nComment=Edit source files\n\
             Exec=/usr/bin/code --new-window %F\nCategories=Development;IDE;\n\
             [Desktop Action Open]\nName=Also Wrong\n",
        );

        let app = parse_desktop_file(&path).expect("parse application desktop entry");
        assert_eq!(app.id, "code");
        assert_eq!(app.name, "Code Editor");
        assert_eq!(app.description, "Edit source files");
        assert_eq!(app.category, "Developer");
        assert_eq!(app.program, "/usr/bin/code");
        assert_eq!(app.args, vec!["--new-window"]);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn excludes_hidden_and_no_display_desktop_entries() {
        let root = temp_dir("desktop-hidden");
        let hidden = write_desktop_entry(
            &root,
            "code",
            &format!("{}Hidden=true\n", desktop_entry("Code", "/usr/bin/code")),
        );
        let no_display = write_desktop_entry(
            &root,
            "google-chrome",
            &format!(
                "{}NoDisplay=true\n",
                desktop_entry("Chrome", "/usr/bin/google-chrome")
            ),
        );

        assert!(parse_desktop_file(&hidden).is_none());
        assert!(parse_desktop_file(&no_display).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn accepts_only_application_type_desktop_entries() {
        let root = temp_dir("desktop-type");
        let link = write_desktop_entry(
            &root,
            "code",
            "[Desktop Entry]\nType=Link\nName=Code\nURL=https://example.invalid\n",
        );
        let missing_type = write_desktop_entry(
            &root,
            "google-chrome",
            "[Desktop Entry]\nName=Chrome\nExec=/usr/bin/google-chrome\n",
        );

        assert!(parse_desktop_file(&link).is_none());
        assert!(parse_desktop_file(&missing_type).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_desktop_entries_override_system_entries_and_unapproved_apps_are_filtered() {
        let root = temp_dir("desktop-precedence");
        let local = root.join("local");
        let system = root.join("system");
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&system).unwrap();
        write_desktop_entry(
            &local,
            "google-chrome",
            &desktop_entry("Local Chrome", "chrome"),
        );
        write_desktop_entry(
            &system,
            "google-chrome",
            &desktop_entry("System Chrome", "chrome"),
        );
        write_desktop_entry(
            &system,
            "unapproved",
            &desktop_entry("Other App", "other-app"),
        );
        write_desktop_entry(&system, "ignore.txt", "not a desktop entry");

        let catalog = load_application_catalog_from([local, system]);
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].name, "Local Chrome");
        assert!(is_approved_launcher_app(&catalog[0]));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_order_is_stable_by_application_name() {
        let root = temp_dir("desktop-sort");
        write_desktop_entry(&root, "google-chrome", &desktop_entry("Zulu", "chrome"));
        write_desktop_entry(&root, "code", &desktop_entry("alpha", "code"));

        let catalog = load_application_catalog_from([root.clone()]);
        assert_eq!(
            catalog
                .iter()
                .map(|app| app.name.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "Zulu"]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_quoted_exec_arguments_and_strips_field_codes() {
        let parsed = parse_exec_tokens("/usr/bin/code --title \"Source Editor\" --new-window %F")
            .expect("parse quoted Exec command");
        assert_eq!(parsed.0, "/usr/bin/code");
        assert_eq!(parsed.1, vec!["--title", "Source Editor", "--new-window"]);
    }

    #[test]
    fn rejects_unbalanced_exec_quotes_and_empty_programs() {
        assert!(parse_exec_tokens("/usr/bin/code \"unfinished").is_none());
        assert!(parse_exec_tokens("''").is_none());
    }

    #[test]
    fn application_commands_keep_arguments_separate_and_force_wayland() {
        let app = AppItem {
            id: "test".into(),
            name: "Test App".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "/usr/bin/test-app".into(),
            args: vec!["argument with spaces".into(), "; touch /tmp/nope".into()],
            is_internal_file_browser: false,
        };
        let command = application_command(&app, None, None);
        let args = command.get_args().collect::<Vec<_>>();
        let envs = command.get_envs().collect::<Vec<_>>();

        assert_eq!(
            command.get_program(),
            std::ffi::OsStr::new("/usr/bin/test-app")
        );
        assert_eq!(
            args,
            vec![
                std::ffi::OsStr::new("argument with spaces"),
                std::ffi::OsStr::new("; touch /tmp/nope")
            ]
        );
        assert!(envs.iter().any(|(key, value)| {
            *key == "GDK_BACKEND" && *value == Some(std::ffi::OsStr::new("wayland"))
        }));
        assert!(envs
            .iter()
            .any(|(key, value)| *key == "DISPLAY" && value.is_none()));
    }

    #[test]
    fn rejects_unsafe_shell_metacharacters_in_program() {
        let bad = AppItem {
            id: "bad".into(),
            name: "Bad App".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "echo; rm -rf /".into(),
            args: Vec::new(),
            is_internal_file_browser: false,
        };
        let err = launch_application(&bad).unwrap_err();
        assert!(err.contains("unsafe characters"));
    }

    #[test]
    fn nested_app_launch_uses_the_host_dbus_session_and_private_wayland_display() {
        let app = AppItem {
            id: "test".into(),
            name: "Test App".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "test-app".into(),
            args: vec!["--new-window".into()],
            is_internal_file_browser: false,
        };

        let command = application_command(&app, Some("wayland-flowork"), None);

        assert_eq!(command.get_program(), "test-app");
        assert_eq!(command.get_args().collect::<Vec<_>>(), vec!["--new-window"]);
        let envs = command.get_envs().collect::<Vec<_>>();
        assert!(envs.iter().any(|(key, value)| *key == "WAYLAND_DISPLAY"
            && *value == Some(std::ffi::OsStr::new("wayland-flowork"))));
        assert!(envs.iter().any(|(key, value)| {
            *key == "GDK_BACKEND" && *value == Some(std::ffi::OsStr::new("wayland"))
        }));
        assert!(envs
            .iter()
            .any(|(key, value)| *key == "DISPLAY" && value.is_none()));
        assert!(envs.iter().any(|(key, value)| {
            *key == "ELECTRON_OZONE_PLATFORM_HINT" && *value == Some(std::ffi::OsStr::new("auto"))
        }));
        for key in ["QT_QPA_PLATFORM", "SDL_VIDEODRIVER"] {
            assert!(envs
                .iter()
                .any(|(name, value)| *name == key && value.is_none()));
        }
    }

    #[test]
    fn native_wayland_launch_does_not_enable_x11_fallback() {
        let app = AppItem {
            id: "test".into(),
            name: "Test App".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "test-app".into(),
            args: Vec::new(),
            is_internal_file_browser: false,
        };

        let command = application_command(&app, Some("wayland-flowork"), None);
        let envs = command.get_envs().collect::<Vec<_>>();

        assert!(envs.iter().any(|(key, value)| {
            *key == "GDK_BACKEND" && *value == Some(std::ffi::OsStr::new("wayland"))
        }));
        assert!(envs
            .iter()
            .any(|(key, value)| *key == "DISPLAY" && value.is_none()));
    }

    #[test]
    fn nested_chrome_launch_forces_wayland_and_uses_the_desktop_profile() {
        let app = AppItem {
            id: "google-chrome".into(),
            name: "Google Chrome".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "google-chrome-stable".into(),
            args: vec![
                "--ozone-platform=x11".into(),
                "--user-data-dir=/home/user/.config/chrome".into(),
                "--new-window".into(),
            ],
            is_internal_file_browser: false,
        };
        let profile_dir = Path::new("/run/user/1000/flowork-nested-chrome-42");

        let command = application_command(&app, Some("wayland-flowork"), Some(profile_dir));

        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec![
                "--new-window",
                "--user-data-dir=/run/user/1000/flowork-nested-chrome-42",
                "--ozone-platform=wayland"
            ]
        );
    }

    #[test]
    fn xfce_web_browser_shortcut_resolves_to_the_default_browser() {
        let (program, args) =
            parse_exec_tokens("exo-open --launch WebBrowser %u").expect("desktop command parses");
        let shortcut = AppItem {
            id: "xfce4-web-browser".into(),
            name: "Web Browser".into(),
            category: "Tools".into(),
            description: "Open the default web browser".into(),
            program,
            args,
            is_internal_file_browser: false,
        };
        let chrome = AppItem {
            id: "google-chrome".into(),
            name: "Google Chrome".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "/usr/bin/google-chrome-stable".into(),
            args: Vec::new(),
            is_internal_file_browser: false,
        };

        let resolved = resolve_web_browser_alias(&shortcut, Some(chrome.clone()))
            .expect("the browser shortcut should resolve")
            .expect("the browser shortcut should select a concrete browser");

        assert_eq!(resolved, chrome);
        assert!(!is_web_browser_alias(&resolved));
    }

    #[test]
    fn xfce_web_browser_shortcut_reports_an_unresolvable_default() {
        let shortcut = AppItem {
            id: "xfce4-web-browser".into(),
            name: "Web Browser".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "exo-open".into(),
            args: vec!["--launch".into(), "WebBrowser".into()],
            is_internal_file_browser: false,
        };

        let error = resolve_web_browser_alias(&shortcut, None).unwrap_err();
        assert!(error.contains("resolve the Web Browser shortcut"));
    }

    #[test]
    fn nested_vscode_launch_uses_a_private_profile_and_new_wayland_window() {
        let app = AppItem {
            id: "code".into(),
            name: "Visual Studio Code".into(),
            category: "Developer".into(),
            description: String::new(),
            program: "/usr/share/code/code".into(),
            args: vec![
                "--reuse-window".into(),
                "--user-data-dir=/home/user/.config/Code".into(),
                "--file-write".into(),
            ],
            is_internal_file_browser: false,
        };
        let profile_dir = Path::new("/run/user/1000/flowork-nested-vscode-42");

        let command = application_command(&app, Some("wayland-flowork"), Some(profile_dir));

        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec![
                "--file-write",
                "--new-window",
                "--ozone-platform=wayland",
                "--user-data-dir=/run/user/1000/flowork-nested-vscode-42",
            ]
        );
    }

    #[test]
    fn normal_app_launch_keeps_direct_command_and_forces_wayland_environment() {
        let app = AppItem {
            id: "test".into(),
            name: "Test App".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "test-app".into(),
            args: vec!["--new-window".into()],
            is_internal_file_browser: false,
        };

        let command = application_command(&app, None, None);

        assert_eq!(command.get_program(), "test-app");
        assert_eq!(command.get_args().collect::<Vec<_>>(), vec!["--new-window"]);
        let envs = command.get_envs().collect::<Vec<_>>();
        assert!(envs.iter().any(|(key, value)| {
            *key == "GDK_BACKEND" && *value == Some(std::ffi::OsStr::new("wayland"))
        }));
        assert!(envs
            .iter()
            .any(|(key, value)| *key == "DISPLAY" && value.is_none()));
    }

    #[test]
    fn non_nested_chrome_launch_replaces_x11_ozone_flag() {
        let app = AppItem {
            id: "google-chrome".into(),
            name: "Google Chrome".into(),
            category: "Tools".into(),
            description: String::new(),
            program: "/usr/bin/google-chrome".into(),
            args: vec![
                "--ozone-platform".into(),
                "x11".into(),
                "--new-window".into(),
            ],
            is_internal_file_browser: false,
        };

        let command = application_command(&app, None, None);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec!["--new-window", "--ozone-platform=wayland"]
        );
    }
}
