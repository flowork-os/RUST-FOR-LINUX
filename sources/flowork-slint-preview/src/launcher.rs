use std::collections::{HashMap, HashSet};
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
        app.id.to_ascii_lowercase().as_str(),
        "alacritty"
            | "google-chrome"
            | "code"
            | "com.microsoft.vscode"
            | "mrflow-agent"
            | "mrflow-cli"
            | "mrflow-connector"
            | "mrflow-router"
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
    let mut nested_args = Vec::with_capacity(args.len() + 5);
    let mut disabled_features = Vec::new();
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        if arg == "--disable-features" {
            if let Some(features) = args.get(index + 1) {
                disabled_features.extend(features.split(',').map(str::to_string));
                index += 2;
                continue;
            }
        } else if let Some(features) = arg.strip_prefix("--disable-features=") {
            disabled_features.extend(features.split(',').map(str::to_string));
        } else if arg == "--ozone-platform" || (profile_dir.is_some() && arg == "--user-data-dir") {
            index += 2;
            continue;
        }

        if arg.starts_with("--ozone-platform=")
            || arg == "--disable-vulkan"
            || (profile_dir.is_some() && arg.starts_with("--user-data-dir="))
            || arg.starts_with("--disable-features=")
        {
            index += 1;
            continue;
        }
        nested_args.push(arg.clone());
        index += 1;
    }

    if let Some(profile_dir) = profile_dir {
        nested_args.push(format!("--user-data-dir={}", profile_dir.display()));
    }
    nested_args.push("--ozone-platform=wayland".into());
    nested_args.push("--disable-vulkan".into());
    for required in ["Vulkan", "VulkanFromANGLE"] {
        if !disabled_features
            .iter()
            .any(|feature| feature.eq_ignore_ascii_case(required))
        {
            disabled_features.push(required.into());
        }
    }
    nested_args.push(format!(
        "--disable-features={}",
        disabled_features.join(",")
    ));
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
    let search_terms = q.split_whitespace().collect::<Vec<_>>();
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
            let searchable = format!(
                "{} {} {} {} {}",
                app.id, app.name, app.description, app.category, app.program
            )
            .to_lowercase();
            search_terms.iter().all(|term| searchable.contains(term))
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

fn executable_exists(program: &str) -> bool {
    let is_executable_file = |path: &Path| {
        let Ok(metadata) = fs::metadata(path) else {
            return false;
        };
        if !metadata.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            true
        }
    };

    let path = Path::new(program);
    if path.components().count() > 1 {
        return is_executable_file(path);
    }

    std::env::var_os("PATH").is_some_and(|path_var| {
        std::env::split_paths(&path_var).any(|directory| is_executable_file(&directory.join(path)))
    })
}

fn parse_desktop_file(path: &Path) -> Option<AppItem> {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
        .filter(|value| value != "C" && value != "POSIX");
    let desktops = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    parse_desktop_file_with(path, locale.as_deref(), &desktops, executable_exists)
}

fn parse_desktop_file_with(
    path: &Path,
    locale: Option<&str>,
    desktops: &[String],
    try_exec_available: impl Fn(&str) -> bool,
) -> Option<AppItem> {
    let content = fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;
    let mut values = HashMap::new();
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
            values.insert(key.trim().to_string(), value.trim().to_string());
        }
    }

    if desktop_boolean(&values, "NoDisplay") == Some(true)
        || desktop_boolean(&values, "Hidden") == Some(true)
        || values.get("Type").map(String::as_str) != Some("Application")
        || !desktop_environment_matches(&values, desktops)
    {
        return None;
    }

    if let Some(try_exec) = values.get("TryExec") {
        if try_exec.is_empty() || !try_exec_available(try_exec) {
            return None;
        }
    }

    let name = localized_desktop_value(&values, "Name", locale)?;
    let name = unescape_desktop_string(name)?;
    let comment = match localized_desktop_value(&values, "Comment", locale) {
        Some(comment) => Some(unescape_desktop_string(comment)?),
        None => None,
    };
    let icon = values.get("Icon").map(String::as_str);
    let categories_raw = values.get("Categories").map(String::as_str);
    let exec_raw = values.get("Exec")?;
    let (program, args) = parse_exec_tokens_with_context(exec_raw, Some(&name), icon, Some(path))?;
    let category = map_desktop_category(categories_raw.unwrap_or_default());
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

fn desktop_boolean(values: &HashMap<String, String>, key: &str) -> Option<bool> {
    values
        .get(key)
        .map(|value| value.eq_ignore_ascii_case("true"))
}

fn desktop_environment_matches(values: &HashMap<String, String>, desktops: &[String]) -> bool {
    let only_show_in = values.get("OnlyShowIn");
    if let Some(only_show_in) = only_show_in {
        if !only_show_in
            .split(';')
            .any(|listed| desktops.iter().any(|current| current == listed))
        {
            return false;
        }
    }

    if let Some(not_show_in) = values.get("NotShowIn") {
        if not_show_in
            .split(';')
            .any(|listed| desktops.iter().any(|current| current == listed))
        {
            return false;
        }
    }
    true
}

fn localized_desktop_value<'a>(
    values: &'a HashMap<String, String>,
    key: &str,
    locale: Option<&str>,
) -> Option<&'a str> {
    if let Some(locale) = locale {
        for candidate in locale_fallbacks(locale) {
            let localized_key = format!("{key}[{candidate}]");
            if let Some(value) = values.get(&localized_key) {
                return Some(value);
            }
        }
    }
    values.get(key).map(String::as_str)
}

fn locale_fallbacks(locale: &str) -> Vec<String> {
    let locale = locale.split('.').next().unwrap_or_default();
    let (base, modifier) = locale
        .split_once('@')
        .map(|(base, modifier)| (base, Some(modifier)))
        .unwrap_or((locale, None));
    let mut candidates = Vec::new();
    if let Some(modifier) = modifier {
        candidates.push(format!("{base}@{modifier}"));
    }
    let mut current = base.to_string();
    while !current.is_empty() {
        if !candidates.iter().any(|candidate| candidate == &current) {
            candidates.push(current.clone());
        }
        let Some(separator) = current.rfind('_') else {
            break;
        };
        current.truncate(separator);
    }
    candidates
}

fn unescape_desktop_string(value: &str) -> Option<String> {
    let mut result = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            result.push(character);
            continue;
        }
        result.push(match characters.next()? {
            's' => ' ',
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '\\' => '\\',
            _ => return None,
        });
    }
    Some(result)
}

#[cfg(test)]
pub fn parse_exec_tokens(exec: &str) -> Option<(String, Vec<String>)> {
    parse_exec_tokens_with_context(exec, None, None, None)
}

fn parse_exec_tokens_with_context(
    exec: &str,
    application_name: Option<&str>,
    icon: Option<&str>,
    desktop_file: Option<&Path>,
) -> Option<(String, Vec<String>)> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_double = false;
    let mut escaped = false;
    let mut token_started = false;

    for ch in exec.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            token_started = true;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => {
                in_double = !in_double;
                token_started = true;
            }
            c if c.is_whitespace() && !in_double => {
                if token_started {
                    tokens.push(std::mem::take(&mut current));
                    token_started = false;
                }
            }
            c => {
                current.push(c);
                token_started = true;
            }
        }
    }
    if in_double || escaped {
        return None;
    }
    if token_started {
        tokens.push(current);
    }
    if tokens.first()?.contains('%') {
        return None;
    }

    let expanded = expand_exec_field_codes(tokens, application_name, icon, desktop_file)?;
    let mut iter = expanded.into_iter();
    let program = iter.next()?;
    if program.trim().is_empty() {
        return None;
    }
    let args: Vec<String> = iter.collect();
    Some((program, args))
}

fn expand_exec_field_codes(
    tokens: Vec<String>,
    application_name: Option<&str>,
    icon: Option<&str>,
    desktop_file: Option<&Path>,
) -> Option<Vec<String>> {
    let mut expanded = Vec::new();
    for token in tokens {
        if matches!(token.as_str(), "%f" | "%F" | "%u" | "%U") {
            continue;
        }
        if token == "%i" {
            if let Some(icon) = icon.filter(|icon| !icon.is_empty()) {
                expanded.push("--icon".to_string());
                expanded.push(icon.to_string());
            }
            continue;
        }

        let mut output = String::with_capacity(token.len());
        let mut characters = token.chars();
        while let Some(character) = characters.next() {
            if character != '%' {
                output.push(character);
                continue;
            }
            match characters.next()? {
                '%' => output.push('%'),
                'c' => output.push_str(application_name?),
                'k' => output.push_str(desktop_file?.to_str()?),
                'f' | 'F' | 'u' | 'U' => return None,
                'd' | 'D' | 'n' | 'N' | 'v' | 'm' => {}
                _ => return None,
            }
        }
        if token.is_empty() || !output.is_empty() {
            expanded.push(output);
        }
    }
    Some(expanded)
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

    fn parse_entry_with(
        root: &Path,
        id: &str,
        content: &str,
        locale: Option<&str>,
        desktops: &[String],
        available: &[&str],
    ) -> Option<AppItem> {
        let path = write_desktop_entry(root, id, content);
        parse_desktop_file_with(&path, locale, desktops, |program| {
            available.contains(&program)
        })
    }

    #[test]
    fn launcher_allows_only_the_selected_desktop_apps() {
        let approved_ids = [
            "alacritty",
            "google-chrome",
            "code",
            "com.microsoft.VSCode",
            "mrflow-agent",
            "mrflow-cli",
            "mrflow-connector",
            "mrflow-router",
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
        assert_eq!(actual.len(), catalog.len(), "catalog IDs must be unique");
    }

    #[test]
    fn vendor_vscode_desktop_id_is_visible_and_matches_multiterm_search() {
        let root = temp_dir("vscode-vendor-id");
        let path = write_desktop_entry(
            &root,
            "com.microsoft.VSCode",
            &desktop_entry("Visual Studio Code", "/usr/share/code/code"),
        );
        let app = parse_desktop_file_with(&path, None, &[], |_| true)
            .expect("parse vendor Visual Studio Code entry");
        assert!(is_approved_launcher_app(&app));

        let results = filter_apps(&[app], "visual code", "All Apps");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "com.microsoft.vscode");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loads_runtime_mrflow_router_entry_as_an_approved_connector_app() {
        let root = temp_dir("mrflow-router-entry");
        write_desktop_entry(
            &root,
            "mrflow-router",
            &desktop_entry("MrFlow Connector", "/usr/local/bin/mrflow-router"),
        );

        let catalog = load_application_catalog_from([root.clone()]);

        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].id, "mrflow-router");
        assert_eq!(catalog[0].name, "MrFlow Connector");
        fs::remove_dir_all(root).unwrap();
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
    fn rejects_unbalanced_exec_quotes_and_empty_double_quoted_programs() {
        assert!(parse_exec_tokens("/usr/bin/code \"unfinished").is_none());
        assert!(parse_exec_tokens("\"\"").is_none());
    }

    #[test]
    fn localized_name_and_comment_prefer_exact_locale() {
        let root = temp_dir("locale-exact");
        let content = format!(
            "{}Name[fr_CA]=Éditeur canadien\nComment[fr_CA]=Édition locale\n",
            desktop_entry("Default Editor", "/usr/bin/code")
        );
        let app = parse_entry_with(&root, "code", &content, Some("fr_CA.UTF-8"), &[], &[])
            .expect("localized entry should load");
        assert_eq!(app.name, "Éditeur canadien");
        assert_eq!(app.description, "Édition locale");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn localized_values_fall_back_from_region_to_language() {
        let root = temp_dir("locale-language");
        let content = format!(
            "{}Name[fr]=Éditeur français\n",
            desktop_entry("Default Editor", "/usr/bin/code")
        );
        let app = parse_entry_with(&root, "code", &content, Some("fr_CA.UTF-8"), &[], &[])
            .expect("language fallback should load");
        assert_eq!(app.name, "Éditeur français");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn localized_values_try_modifier_before_unmodified_locale() {
        let root = temp_dir("locale-modifier");
        let content = format!(
            "{}Name[fr_CA@euro]=Éditeur euro\nName[fr_CA]=Éditeur canadien\n",
            desktop_entry("Default Editor", "/usr/bin/code")
        );
        let app = parse_entry_with(&root, "code", &content, Some("fr_CA@euro.UTF-8"), &[], &[])
            .expect("modifier locale should load");
        assert_eq!(app.name, "Éditeur euro");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn c_locale_uses_untranslated_desktop_values() {
        let root = temp_dir("locale-c");
        let content = format!(
            "{}Name[fr]=Éditeur français\n",
            desktop_entry("Default Editor", "/usr/bin/code")
        );
        let app = parse_entry_with(&root, "code", &content, Some("C"), &[], &[])
            .expect("default locale should load");
        assert_eq!(app.name, "Default Editor");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn desktop_string_values_unescape_freedesktop_sequences() {
        let root = temp_dir("desktop-unescape");
        let content = format!(
            "{}Name=Flowork\\sEditor\\\\Tools\nComment=Line\\nTwo\\tTabbed\n",
            desktop_entry("Fallback", "/usr/bin/code")
        );
        let app = parse_entry_with(&root, "code", &content, None, &[], &[])
            .expect("escaped desktop string should load");
        assert_eq!(app.name, "Flowork Editor\\Tools");
        assert_eq!(app.description, "Line\nTwo\tTabbed");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_desktop_string_escape_is_rejected() {
        let root = temp_dir("desktop-bad-escape");
        let content = format!(
            "{}Name=Invalid\\qName\n",
            desktop_entry("Fallback", "/usr/bin/code")
        );
        assert!(parse_entry_with(&root, "code", &content, None, &[], &[]).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_show_in_accepts_a_current_desktop_match() {
        let root = temp_dir("only-show-in-match");
        let content = format!(
            "{}OnlyShowIn=Flowork;GNOME;\n",
            desktop_entry("Code", "/usr/bin/code")
        );
        let app = parse_entry_with(&root, "code", &content, None, &["Flowork".to_string()], &[]);
        assert!(app.is_some());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_show_in_hides_apps_when_desktop_does_not_match() {
        let root = temp_dir("only-show-in-mismatch");
        let content = format!(
            "{}OnlyShowIn=GNOME;KDE;\n",
            desktop_entry("Code", "/usr/bin/code")
        );
        assert!(
            parse_entry_with(&root, "code", &content, None, &["Flowork".to_string()], &[])
                .is_none()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn not_show_in_hides_apps_for_matching_desktop() {
        let root = temp_dir("not-show-in");
        let content = format!(
            "{}NotShowIn=Flowork;\n",
            desktop_entry("Code", "/usr/bin/code")
        );
        assert!(
            parse_entry_with(&root, "code", &content, None, &["Flowork".to_string()], &[])
                .is_none()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn try_exec_hides_entries_when_the_required_program_is_missing() {
        let root = temp_dir("try-exec");
        let content = format!(
            "{}TryExec=required-code\n",
            desktop_entry("Code", "/usr/bin/code")
        );
        assert!(
            parse_entry_with(&root, "code", &content, None, &[], &[]).is_none(),
            "missing TryExec must hide the application"
        );
        assert!(
            parse_entry_with(&root, "code", &content, None, &[], &["required-code"]).is_some(),
            "available TryExec must keep the application"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exec_backslash_escapes_spaces_without_using_a_shell() {
        assert_eq!(
            parse_exec_tokens("/usr/bin/code Source\\ File"),
            Some(("/usr/bin/code".into(), vec!["Source File".to_string()]))
        );
        assert_eq!(parse_exec_tokens("/usr/bin/code trailing\\"), None);
    }

    #[test]
    fn exec_file_and_url_field_codes_are_removed_without_inventing_arguments() {
        for field in ["%f", "%F", "%u", "%U"] {
            assert_eq!(
                parse_exec_tokens(&format!("/usr/bin/code --new-window {field}")),
                Some(("/usr/bin/code".into(), vec!["--new-window".into()])),
                "field code {field} must be omitted when no file or URL was requested"
            );
        }
    }

    #[test]
    fn exec_icon_field_code_expands_to_icon_option_and_name() {
        assert_eq!(
            parse_exec_tokens_with_context(
                "/usr/bin/code %i",
                Some("Code"),
                Some("flowork-code"),
                None
            ),
            Some((
                "/usr/bin/code".into(),
                vec!["--icon".into(), "flowork-code".into()]
            ))
        );
    }

    #[test]
    fn exec_icon_field_code_is_omitted_when_desktop_entry_has_no_icon() {
        assert_eq!(
            parse_exec_tokens_with_context("/usr/bin/code %i", Some("Code"), None, None),
            Some(("/usr/bin/code".into(), vec![]))
        );
    }

    #[test]
    fn exec_application_name_field_code_uses_localized_display_name() {
        assert_eq!(
            parse_exec_tokens_with_context("/usr/bin/code --class=%c", Some("Éditeur"), None, None),
            Some(("/usr/bin/code".into(), vec!["--class=Éditeur".into()]))
        );
    }

    #[test]
    fn exec_desktop_file_field_code_expands_to_absolute_source_path() {
        let desktop_file = Path::new("/usr/share/applications/code.desktop");
        assert_eq!(
            parse_exec_tokens_with_context(
                "/usr/bin/code --desktop-file=%k",
                Some("Code"),
                None,
                Some(desktop_file)
            ),
            Some((
                "/usr/bin/code".into(),
                vec!["--desktop-file=/usr/share/applications/code.desktop".into()]
            ))
        );
    }

    #[test]
    fn exec_double_percent_field_code_becomes_one_literal_percent() {
        assert_eq!(
            parse_exec_tokens("/usr/bin/code --rate=50%%"),
            Some(("/usr/bin/code".into(), vec!["--rate=50%".into()]))
        );
    }

    #[test]
    fn deprecated_exec_field_codes_do_not_leak_into_argv() {
        assert_eq!(
            parse_exec_tokens("/usr/bin/code %d %D %n %N %v %m"),
            Some(("/usr/bin/code".into(), vec![]))
        );
    }

    #[test]
    fn rejects_unknown_exec_field_codes() {
        assert!(parse_exec_tokens("/usr/bin/code %q").is_none());
    }

    #[test]
    fn rejects_field_codes_in_executable_and_embedded_file_codes() {
        assert!(parse_exec_tokens("/usr/bin/%c %F").is_none());
        assert!(parse_exec_tokens("/usr/bin/code --input=%f").is_none());
    }

    #[test]
    fn preserves_quoted_empty_exec_arguments() {
        assert_eq!(
            parse_exec_tokens("/usr/bin/code \"\""),
            Some(("/usr/bin/code".into(), vec!["".into()]))
        );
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
                "--ozone-platform=wayland",
                "--disable-vulkan",
                "--disable-features=Vulkan,VulkanFromANGLE"
            ]
        );
    }

    #[test]
    fn chromium_wayland_args_preserve_and_extend_disabled_features() {
        let args = chromium_wayland_args(
            &[
                "--disable-features=Translate,BackForwardCache".into(),
                "--disable-vulkan".into(),
                "--ozone-platform=wayland".into(),
            ],
            None,
        );

        assert_eq!(
            args,
            vec![
                "--ozone-platform=wayland",
                "--disable-vulkan",
                "--disable-features=Translate,BackForwardCache,Vulkan,VulkanFromANGLE"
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
            vec![
                "--new-window",
                "--ozone-platform=wayland",
                "--disable-vulkan",
                "--disable-features=Vulkan,VulkanFromANGLE"
            ]
        );
    }
}
