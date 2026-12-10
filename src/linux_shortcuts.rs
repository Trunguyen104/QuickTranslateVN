//! Automatic DE/WM shortcut registration fallback (when XDG Portal `GlobalShortcuts` is
//! unavailable) and full removal on uninstall across GNOME, Cinnamon, XFCE, Niri, Hyprland,
//! Sway, and i3.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::linux_portal::{command_exists, current_desktop};

const KDL_BEGIN: &str = "// BEGIN QuickTranslateVN";
const KDL_END: &str = "// END QuickTranslateVN";
const HASH_BEGIN: &str = "# BEGIN QuickTranslateVN";
const HASH_END: &str = "# END QuickTranslateVN";

const GNOME_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const GNOME_ITEM_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const GNOME_OCR_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/quicktranslatevn-ocr/";
const GNOME_SEL_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/quicktranslatevn-translate/";

const CINNAMON_SCHEMA: &str = "org.cinnamon.desktop.keybindings";
const CINNAMON_ITEM_SCHEMA: &str = "org.cinnamon.desktop.keybindings.custom-keybinding";
const CINNAMON_OCR_ID: &str = "quicktranslatevn-ocr";
const CINNAMON_SEL_ID: &str = "quicktranslatevn-translate";

fn resolve_cli_binary() -> String {
    if Path::new("/usr/bin/quick-translate-vn").is_file() {
        return "quick-translate-vn".to_string();
    }
    std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "quick-translate-vn".to_string())
}

fn run_cmd_with_optional_dbus(bin: &str, args: &[&str]) -> Option<Output> {
    if !command_exists(bin) {
        return None;
    }
    let has_bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty());
    if has_bus || !command_exists("dbus-run-session") {
        Command::new(bin).args(args).output().ok()
    } else {
        let mut full_args = Vec::with_capacity(args.len() + 2);
        full_args.push("--");
        full_args.push(bin);
        full_args.extend_from_slice(args);
        Command::new("dbus-run-session")
            .args(&full_args)
            .output()
            .ok()
    }
}

fn split_shortcut_parts(spec: &str) -> Option<(Vec<&'static str>, String)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("None") {
        return None;
    }
    let mut mods = Vec::new();
    let mut main_key: Option<String> = None;

    for part in trimmed.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => mods.push("CTRL"),
            "ALT" | "OPTION" | "OPT" => mods.push("ALT"),
            "SHIFT" => mods.push("SHIFT"),
            "WIN" | "SUPER" | "CMD" | "COMMAND" | "META" => mods.push("SUPER"),
            k => main_key = Some(k.to_string()),
        }
    }

    let key = main_key?;
    Some((mods, key))
}

pub fn to_gtk_accelerator(spec: &str) -> Option<String> {
    let (mods, key) = split_shortcut_parts(spec)?;
    let mut out = String::new();
    for m in mods {
        match m {
            "CTRL" => out.push_str("<Control>"),
            "ALT" => out.push_str("<Alt>"),
            "SHIFT" => out.push_str("<Shift>"),
            "SUPER" => out.push_str("<Super>"),
            _ => {}
        }
    }
    let key_part = match key.as_str() {
        "SPACE" => "space".to_string(),
        "BACKQUOTE" | "`" | "~" => "grave".to_string(),
        k if k.starts_with('F') && k[1..].chars().all(|c| c.is_ascii_digit()) => k.to_string(),
        k => k.to_ascii_lowercase(),
    };
    out.push_str(&key_part);
    Some(out)
}

pub fn to_niri_shortcut(spec: &str) -> Option<String> {
    let (mods, key) = split_shortcut_parts(spec)?;
    let mut parts: Vec<String> = mods
        .into_iter()
        .map(|m| match m {
            "CTRL" => "Ctrl".to_string(),
            "ALT" => "Alt".to_string(),
            "SHIFT" => "Shift".to_string(),
            "SUPER" => "Super".to_string(),
            _ => m.to_string(),
        })
        .collect();
    let key_part = match key.as_str() {
        "SPACE" => "Space".to_string(),
        "BACKQUOTE" | "`" | "~" => "Grave".to_string(),
        k if k.starts_with('F') && k[1..].chars().all(|c| c.is_ascii_digit()) => k.to_string(),
        k => k.to_ascii_uppercase(),
    };
    parts.push(key_part);
    Some(parts.join("+"))
}

pub fn to_hyprland_bind(spec: &str) -> Option<(String, String)> {
    let (mods, key) = split_shortcut_parts(spec)?;
    let mod_str = mods
        .into_iter()
        .map(|m| match m {
            "CTRL" => "CTRL",
            "ALT" => "ALT",
            "SHIFT" => "SHIFT",
            "SUPER" => "SUPER",
            _ => m,
        })
        .collect::<Vec<_>>()
        .join(" ");
    let key_part = match key.as_str() {
        "SPACE" => "space".to_string(),
        "BACKQUOTE" | "`" | "~" => "grave".to_string(),
        k if k.starts_with('F') && k[1..].chars().all(|c| c.is_ascii_digit()) => k.to_string(),
        k => k.to_ascii_uppercase(),
    };
    Some((mod_str, key_part))
}

pub fn to_sway_i3_shortcut(spec: &str) -> Option<String> {
    let (mods, key) = split_shortcut_parts(spec)?;
    let mut parts: Vec<String> = mods
        .into_iter()
        .map(|m| match m {
            "CTRL" => "Control".to_string(),
            "ALT" => "Mod1".to_string(),
            "SHIFT" => "Shift".to_string(),
            "SUPER" => "Mod4".to_string(),
            _ => m.to_string(),
        })
        .collect();
    let key_part = match key.as_str() {
        "SPACE" => "space".to_string(),
        "BACKQUOTE" | "`" | "~" => "grave".to_string(),
        k if k.starts_with('F') && k[1..].chars().all(|c| c.is_ascii_digit()) => k.to_string(),
        k => k.to_ascii_lowercase(),
    };
    parts.push(key_part);
    Some(parts.join("+"))
}

pub(crate) fn parse_gsettings_str_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "@as []" || trimmed == "[]" {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' || c == '"' {
            let quote = c;
            let mut val = String::new();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(esc) = chars.next() {
                        val.push(esc);
                    }
                } else if ch == quote {
                    break;
                } else {
                    val.push(ch);
                }
            }
            if !val.is_empty() {
                items.push(val);
            }
        }
    }
    items
}

pub(crate) fn format_gsettings_str_list(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let inner = items
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "\\'")))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{}]", inner)
}

pub(crate) fn remove_marked_block(
    existing: &str,
    begin_marker: &str,
    end_marker: &str,
) -> Option<String> {
    let mut out_lines: Vec<&str> = Vec::new();
    let mut inside = false;
    let mut found = false;
    let mut skipped_trailing_blank = false;
    let mut had_blank_before = false;
    let mut has_content_after = false;

    for line in existing.lines() {
        let trim = line.trim();
        if !inside && trim == begin_marker {
            inside = true;
            found = true;
            had_blank_before = out_lines.last().is_some_and(|l| l.trim().is_empty());
            has_content_after = false;
            continue;
        }
        if inside {
            if trim == end_marker {
                inside = false;
                skipped_trailing_blank = true;
            }
            continue;
        }
        if skipped_trailing_blank {
            skipped_trailing_blank = false;
            if trim.is_empty() && had_blank_before {
                continue;
            }
        }
        if found && !trim.is_empty() {
            has_content_after = true;
        }
        out_lines.push(line);
    }

    if !found {
        return None;
    }

    if had_blank_before
        && !has_content_after
        && out_lines.last().is_some_and(|l| l.trim().is_empty())
    {
        out_lines.pop();
    }

    let mut joined = out_lines.join("\n");
    if existing.ends_with('\n') && !joined.is_empty() {
        joined.push('\n');
    }
    Some(joined)
}

fn has_manual_qtvn_bind(content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    lower.contains("quick-translate-vn")
        && (lower.contains("--ocr") || lower.contains("--translate"))
}

/// Locates the closing `}` byte offset of a top-level `binds { ... }` block in KDL.
fn find_niri_binds_close_brace(src: &str) -> Option<usize> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut in_binds = false;
    let mut in_string = false;
    let mut in_line_comment = false;
    let mut block_comment_depth = 0usize;

    while i < n {
        let b = bytes[i];
        if in_line_comment {
            if b == b'\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if block_comment_depth > 0 {
            if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
                block_comment_depth += 1;
                i += 2;
                continue;
            }
            if b == b'*' && i + 1 < n && bytes[i + 1] == b'/' {
                block_comment_depth -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_string {
            if b == b'\\' && i + 1 < n {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            block_comment_depth = 1;
            i += 2;
            continue;
        }
        if b == b'"' {
            in_string = true;
            i += 1;
            continue;
        }

        if depth == 0 && !in_binds && src[i..].starts_with("binds") {
            let prev_ok =
                i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'\r' | b';' | b'}');
            if prev_ok {
                let mut j = i + 5;
                while j < n && matches!(bytes[j], b' ' | b'\t' | b'\r' | b'\n') {
                    j += 1;
                }
                if j < n && bytes[j] == b'{' {
                    in_binds = true;
                    depth = 1;
                    i = j + 1;
                    continue;
                }
            }
        }

        if b == b'{' {
            depth += 1;
        } else if b == b'}' && depth > 0 {
            depth -= 1;
            if in_binds && depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

pub(crate) fn patch_niri_config(
    existing: &str,
    ocr_key: Option<&str>,
    sel_key: Option<&str>,
    bin: &str,
) -> Option<String> {
    let stripped = remove_marked_block(existing, KDL_BEGIN, KDL_END);
    let base = stripped.as_deref().unwrap_or(existing);

    if ocr_key.is_none() && sel_key.is_none() {
        return stripped;
    }
    if has_manual_qtvn_bind(base) {
        return None;
    }

    let escaped_bin = bin.replace('\\', "\\\\").replace('"', "\\\"");
    let mut entries = Vec::new();
    if let Some(k) = ocr_key {
        entries.push(format!(
            "    {} {{ spawn \"{}\" \"--ocr\"; }}",
            k, escaped_bin
        ));
    }
    if let Some(k) = sel_key {
        entries.push(format!(
            "    {} {{ spawn \"{}\" \"--translate\"; }}",
            k, escaped_bin
        ));
    }

    let result = if let Some(close_idx) = find_niri_binds_close_brace(base) {
        let before = &base[..close_idx];
        let after = &base[close_idx..];
        let line_start = before.rfind('\n').map(|p| p + 1).unwrap_or(0);
        let close_indent = &before[line_start..];
        let before_trimmed_end = before[..line_start].trim_end_matches('\r');

        let mut block = String::new();
        block.push_str(before_trimmed_end);
        if !before_trimmed_end.is_empty() && !before_trimmed_end.ends_with('\n') {
            block.push('\n');
        }
        block.push_str(&format!("    {}\n", KDL_BEGIN));
        for e in &entries {
            block.push_str(e);
            block.push('\n');
        }
        block.push_str(&format!("    {}\n", KDL_END));
        block.push_str(close_indent);
        block.push_str(after);
        block
    } else {
        let mut block = base.to_string();
        if !block.is_empty() && !block.ends_with('\n') {
            block.push('\n');
        }
        if !block.is_empty() && !block.ends_with("\n\n") {
            block.push('\n');
        }
        block.push_str(KDL_BEGIN);
        block.push('\n');
        block.push_str("binds {\n");
        for e in &entries {
            block.push_str(e);
            block.push('\n');
        }
        block.push_str("}\n");
        block.push_str(KDL_END);
        block.push('\n');
        block
    };

    if result == existing {
        None
    } else {
        Some(result)
    }
}

pub(crate) fn patch_hash_wm_config(existing: &str, lines: &[String]) -> Option<String> {
    let stripped = remove_marked_block(existing, HASH_BEGIN, HASH_END);
    let base = stripped.as_deref().unwrap_or(existing);

    if lines.is_empty() {
        return stripped;
    }
    if has_manual_qtvn_bind(base) {
        return None;
    }

    let mut out = base.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(HASH_BEGIN);
    out.push('\n');
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(HASH_END);
    out.push('\n');

    if out == existing {
        None
    } else {
        Some(out)
    }
}

fn xdg_config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

fn niri_config_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NIRI_CONFIG").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    xdg_config_home().map(|c| c.join("niri").join("config.kdl"))
}

fn hyprland_config_path() -> Option<PathBuf> {
    xdg_config_home().map(|c| c.join("hypr").join("hyprland.conf"))
}

fn sway_config_path() -> Option<PathBuf> {
    xdg_config_home().map(|c| c.join("sway").join("config"))
}

fn i3_config_path() -> Option<PathBuf> {
    xdg_config_home().map(|c| c.join("i3").join("config"))
}

fn is_safe_writable_config(path: &Path) -> bool {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            if let Ok(target) = fs::read_link(path) {
                if target.to_string_lossy().contains("/nix/store") {
                    return false;
                }
            }
        }
        return OpenOptions::new().write(true).open(path).is_ok();
    }
    if let Some(parent) = path.parent() {
        return parent.exists() || fs::create_dir_all(parent).is_ok();
    }
    false
}

fn write_niri_config_validated(path: &Path, content: &str) -> bool {
    if !is_safe_writable_config(path) {
        return false;
    }
    if command_exists("niri") {
        let tmp = std::env::temp_dir().join(format!("qtvn_niri_val_{}.kdl", std::process::id()));
        if fs::write(&tmp, content).is_err() {
            return false;
        }
        let valid = Command::new("niri")
            .args(["validate", "-c"])
            .arg(&tmp)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let _ = fs::remove_file(&tmp);
        if !valid {
            return false;
        }
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(path, content).is_ok()
}

fn apply_niri_shortcuts(ocr_spec: &str, sel_spec: &str) -> bool {
    let Some(path) = niri_config_path() else {
        return false;
    };
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let ocr_key = to_niri_shortcut(ocr_spec);
    let sel_key = to_niri_shortcut(sel_spec);
    let bin = resolve_cli_binary();

    if let Some(updated) =
        patch_niri_config(&existing, ocr_key.as_deref(), sel_key.as_deref(), &bin)
    {
        return write_niri_config_validated(&path, &updated);
    }
    existing.contains(KDL_BEGIN) || has_manual_qtvn_bind(&existing)
}

fn remove_niri_shortcuts() -> bool {
    let Some(path) = niri_config_path() else {
        return false;
    };
    let Ok(existing) = fs::read_to_string(&path) else {
        return false;
    };
    let Some(cleaned) = remove_marked_block(&existing, KDL_BEGIN, KDL_END) else {
        return false;
    };
    write_niri_config_validated(&path, &cleaned)
}

fn apply_hyprland_shortcuts(ocr_spec: &str, sel_spec: &str) -> bool {
    let Some(path) = hyprland_config_path() else {
        return false;
    };
    if !path.parent().is_some_and(Path::exists) && !path.exists() {
        return false;
    }
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let bin = resolve_cli_binary();
    let mut lines = Vec::new();
    if let Some((mods, key)) = to_hyprland_bind(ocr_spec) {
        lines.push(format!("bind = {}, {}, exec, {} --ocr", mods, key, bin));
    }
    if let Some((mods, key)) = to_hyprland_bind(sel_spec) {
        lines.push(format!(
            "bind = {}, {}, exec, {} --translate",
            mods, key, bin
        ));
    }
    if let Some(updated) = patch_hash_wm_config(&existing, &lines) {
        return is_safe_writable_config(&path) && fs::write(&path, updated).is_ok();
    }
    existing.contains(HASH_BEGIN) || has_manual_qtvn_bind(&existing)
}

fn remove_hyprland_shortcuts() -> bool {
    let Some(path) = hyprland_config_path() else {
        return false;
    };
    let Ok(existing) = fs::read_to_string(&path) else {
        return false;
    };
    let Some(cleaned) = remove_marked_block(&existing, HASH_BEGIN, HASH_END) else {
        return false;
    };
    is_safe_writable_config(&path) && fs::write(&path, cleaned).is_ok()
}

fn apply_sway_or_i3_shortcuts(
    path: Option<PathBuf>,
    reload_bin: &str,
    ocr_spec: &str,
    sel_spec: &str,
) -> bool {
    let Some(path) = path else {
        return false;
    };
    if !path.exists() {
        return false;
    }
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let bin = resolve_cli_binary();
    let mut lines = Vec::new();
    if let Some(k) = to_sway_i3_shortcut(ocr_spec) {
        lines.push(format!("bindsym {} exec --no-startup-id {} --ocr", k, bin));
    }
    if let Some(k) = to_sway_i3_shortcut(sel_spec) {
        lines.push(format!(
            "bindsym {} exec --no-startup-id {} --translate",
            k, bin
        ));
    }
    if let Some(updated) = patch_hash_wm_config(&existing, &lines) {
        if is_safe_writable_config(&path) && fs::write(&path, updated).is_ok() {
            if command_exists(reload_bin) {
                let _ = Command::new(reload_bin).arg("reload").output();
            }
            return true;
        }
        return false;
    }
    existing.contains(HASH_BEGIN) || has_manual_qtvn_bind(&existing)
}

fn remove_sway_or_i3_shortcuts(path: Option<PathBuf>, reload_bin: &str, sock_env: &str) -> bool {
    let Some(path) = path else {
        return false;
    };
    let Ok(existing) = fs::read_to_string(&path) else {
        return false;
    };
    let Some(cleaned) = remove_marked_block(&existing, HASH_BEGIN, HASH_END) else {
        return false;
    };
    if is_safe_writable_config(&path) && fs::write(&path, cleaned).is_ok() {
        if std::env::var_os(sock_env).is_some() && command_exists(reload_bin) {
            let _ = Command::new(reload_bin).arg("reload").output();
        }
        return true;
    }
    false
}

fn apply_gnome_shortcuts(ocr_spec: &str, sel_spec: &str) -> bool {
    let Some(out) =
        run_cmd_with_optional_dbus("gsettings", &["get", GNOME_SCHEMA, "custom-keybindings"])
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let mut list = parse_gsettings_str_list(&String::from_utf8_lossy(&out.stdout));
    let bin = resolve_cli_binary();

    let mut upsert = |path: &str, name: &str, cmd_arg: &str, spec: &str| {
        if let Some(accel) = to_gtk_accelerator(spec) {
            if !list.iter().any(|s| s == path) {
                list.push(path.to_string());
            }
            let schema_path = format!("{}:{}", GNOME_ITEM_SCHEMA, path);
            let cmd = format!("{} {}", bin, cmd_arg);
            let _ = run_cmd_with_optional_dbus("gsettings", &["set", &schema_path, "name", name]);
            let _ =
                run_cmd_with_optional_dbus("gsettings", &["set", &schema_path, "command", &cmd]);
            let _ =
                run_cmd_with_optional_dbus("gsettings", &["set", &schema_path, "binding", &accel]);
        } else {
            list.retain(|s| s != path);
        }
    };

    upsert(GNOME_OCR_PATH, "QuickTranslateVN OCR", "--ocr", ocr_spec);
    upsert(
        GNOME_SEL_PATH,
        "QuickTranslateVN Translate",
        "--translate",
        sel_spec,
    );

    let formatted = format_gsettings_str_list(&list);
    run_cmd_with_optional_dbus(
        "gsettings",
        &["set", GNOME_SCHEMA, "custom-keybindings", &formatted],
    )
    .is_some_and(|o| o.status.success())
}

fn remove_gnome_shortcuts() -> bool {
    let Some(out) =
        run_cmd_with_optional_dbus("gsettings", &["get", GNOME_SCHEMA, "custom-keybindings"])
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let mut list = parse_gsettings_str_list(&String::from_utf8_lossy(&out.stdout));
    let before = list.len();
    list.retain(|s| s != GNOME_OCR_PATH && s != GNOME_SEL_PATH);
    if list.len() == before {
        return false;
    }
    let formatted = format_gsettings_str_list(&list);
    let _ = run_cmd_with_optional_dbus(
        "gsettings",
        &["set", GNOME_SCHEMA, "custom-keybindings", &formatted],
    );
    for path in [GNOME_OCR_PATH, GNOME_SEL_PATH] {
        let schema_path = format!("{}:{}", GNOME_ITEM_SCHEMA, path);
        let _ = run_cmd_with_optional_dbus("gsettings", &["reset-recursively", &schema_path]);
    }
    true
}

fn apply_cinnamon_shortcuts(ocr_spec: &str, sel_spec: &str) -> bool {
    let Some(out) =
        run_cmd_with_optional_dbus("gsettings", &["get", CINNAMON_SCHEMA, "custom-list"])
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let mut list = parse_gsettings_str_list(&String::from_utf8_lossy(&out.stdout));
    let bin = resolve_cli_binary();

    let mut upsert = |id: &str, name: &str, cmd_arg: &str, spec: &str| {
        if let Some(accel) = to_gtk_accelerator(spec) {
            if !list.iter().any(|s| s == id) {
                list.push(id.to_string());
            }
            let schema_path = format!(
                "{}:/org/cinnamon/desktop/keybindings/custom-keybindings/{}/",
                CINNAMON_ITEM_SCHEMA, id
            );
            let cmd = format!("{} {}", bin, cmd_arg);
            let binding_arr = format!("['{}']", accel);
            let _ = run_cmd_with_optional_dbus("gsettings", &["set", &schema_path, "name", name]);
            let _ =
                run_cmd_with_optional_dbus("gsettings", &["set", &schema_path, "command", &cmd]);
            let _ = run_cmd_with_optional_dbus(
                "gsettings",
                &["set", &schema_path, "binding", &binding_arr],
            );
        } else {
            list.retain(|s| s != id);
        }
    };

    upsert(CINNAMON_OCR_ID, "QuickTranslateVN OCR", "--ocr", ocr_spec);
    upsert(
        CINNAMON_SEL_ID,
        "QuickTranslateVN Translate",
        "--translate",
        sel_spec,
    );

    let formatted = format_gsettings_str_list(&list);
    run_cmd_with_optional_dbus(
        "gsettings",
        &["set", CINNAMON_SCHEMA, "custom-list", &formatted],
    )
    .is_some_and(|o| o.status.success())
}

fn remove_cinnamon_shortcuts() -> bool {
    let Some(out) =
        run_cmd_with_optional_dbus("gsettings", &["get", CINNAMON_SCHEMA, "custom-list"])
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let mut list = parse_gsettings_str_list(&String::from_utf8_lossy(&out.stdout));
    let before = list.len();
    list.retain(|s| s != CINNAMON_OCR_ID && s != CINNAMON_SEL_ID);
    if list.len() == before {
        return false;
    }
    let formatted = format_gsettings_str_list(&list);
    let _ = run_cmd_with_optional_dbus(
        "gsettings",
        &["set", CINNAMON_SCHEMA, "custom-list", &formatted],
    );
    for id in [CINNAMON_OCR_ID, CINNAMON_SEL_ID] {
        let schema_path = format!(
            "{}:/org/cinnamon/desktop/keybindings/custom-keybindings/{}/",
            CINNAMON_ITEM_SCHEMA, id
        );
        let _ = run_cmd_with_optional_dbus("gsettings", &["reset-recursively", &schema_path]);
    }
    true
}

fn apply_xfce_shortcuts(ocr_spec: &str, sel_spec: &str) -> bool {
    if !command_exists("xfconf-query") {
        return false;
    }
    let _ = remove_xfce_shortcuts();
    let bin = resolve_cli_binary();
    let mut ok_any = false;
    for (spec, arg) in [(ocr_spec, "--ocr"), (sel_spec, "--translate")] {
        if let Some(accel) = to_gtk_accelerator(spec) {
            let prop = format!("/commands/custom/{}", accel);
            let val = format!("{} {}", bin, arg);
            if run_cmd_with_optional_dbus(
                "xfconf-query",
                &[
                    "-c",
                    "xfce4-keyboard-shortcuts",
                    "-p",
                    &prop,
                    "-n",
                    "-t",
                    "string",
                    "-s",
                    &val,
                ],
            )
            .is_some_and(|o| o.status.success())
            {
                ok_any = true;
            }
        }
    }
    ok_any
}

fn remove_xfce_shortcuts() -> bool {
    let Some(out) = run_cmd_with_optional_dbus(
        "xfconf-query",
        &[
            "-c",
            "xfce4-keyboard-shortcuts",
            "-p",
            "/commands/custom",
            "-l",
            "-v",
        ],
    ) else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let mut removed = false;
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if line.contains("quick-translate-vn")
            && (line.contains("--ocr") || line.contains("--translate"))
        {
            if let Some(prop) = line.split_whitespace().next() {
                let _ = run_cmd_with_optional_dbus(
                    "xfconf-query",
                    &["-c", "xfce4-keyboard-shortcuts", "-p", prop, "-r"],
                );
                removed = true;
            }
        }
    }
    removed
}

/// Automatically registers `ocr_spec` (`--ocr`) and `sel_spec` (`--translate`) with the active DE/WM
/// when XDG Portal `GlobalShortcuts` is unavailable.
pub fn sync_de_shortcuts(ocr_spec: &str, sel_spec: &str) -> Option<&'static str> {
    let desktop = current_desktop();
    if desktop.contains("niri") {
        apply_niri_shortcuts(ocr_spec, sel_spec).then_some("niri")
    } else if desktop.contains("cinnamon") {
        apply_cinnamon_shortcuts(ocr_spec, sel_spec).then_some("cinnamon")
    } else if desktop.contains("gnome") || desktop.contains("ubuntu") || desktop.contains("pop") {
        apply_gnome_shortcuts(ocr_spec, sel_spec).then_some("gnome")
    } else if desktop.contains("xfce") {
        apply_xfce_shortcuts(ocr_spec, sel_spec).then_some("xfce")
    } else if desktop.contains("hypr") {
        apply_hyprland_shortcuts(ocr_spec, sel_spec).then_some("hyprland")
    } else if desktop.contains("sway") {
        apply_sway_or_i3_shortcuts(sway_config_path(), "swaymsg", ocr_spec, sel_spec)
            .then_some("sway")
    } else if desktop.contains("i3") {
        apply_sway_or_i3_shortcuts(i3_config_path(), "i3-msg", ocr_spec, sel_spec).then_some("i3")
    } else {
        None
    }
}

/// Removes all QuickTranslateVN-managed shortcut entries across every supported DE/WM config.
pub fn remove_de_shortcuts() -> Vec<&'static str> {
    let mut cleaned = Vec::new();
    if remove_niri_shortcuts() {
        cleaned.push("niri");
    }
    if remove_hyprland_shortcuts() {
        cleaned.push("hyprland");
    }
    if remove_sway_or_i3_shortcuts(sway_config_path(), "swaymsg", "SWAYSOCK") {
        cleaned.push("sway");
    }
    if remove_sway_or_i3_shortcuts(i3_config_path(), "i3-msg", "I3SOCK") {
        cleaned.push("i3");
    }
    if remove_gnome_shortcuts() {
        cleaned.push("gnome");
    }
    if remove_cinnamon_shortcuts() {
        cleaned.push("cinnamon");
    }
    if remove_xfce_shortcuts() {
        cleaned.push("xfce");
    }
    cleaned
}

pub fn has_any_managed_shortcuts() -> bool {
    for (path_opt, marker) in [
        (niri_config_path(), KDL_BEGIN),
        (hyprland_config_path(), HASH_BEGIN),
        (sway_config_path(), HASH_BEGIN),
        (i3_config_path(), HASH_BEGIN),
    ] {
        if let Some(p) = path_opt {
            if fs::read_to_string(p).is_ok_and(|c| c.contains(marker)) {
                return true;
            }
        }
    }
    if let Some(out) =
        run_cmd_with_optional_dbus("gsettings", &["get", GNOME_SCHEMA, "custom-keybindings"])
    {
        if out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains("quicktranslatevn-")
        {
            return true;
        }
    }
    if let Some(out) =
        run_cmd_with_optional_dbus("gsettings", &["get", CINNAMON_SCHEMA, "custom-list"])
    {
        if out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains("quicktranslatevn-")
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_shortcuts_for_all_de_wm_formats() {
        assert_eq!(to_gtk_accelerator("Alt+S").as_deref(), Some("<Alt>s"));
        assert_eq!(
            to_gtk_accelerator("Ctrl+Shift+T").as_deref(),
            Some("<Control><Shift>t")
        );
        assert_eq!(
            to_gtk_accelerator("Super+Space").as_deref(),
            Some("<Super>space")
        );
        assert_eq!(to_gtk_accelerator("F8").as_deref(), Some("F8"));
        assert_eq!(to_gtk_accelerator("None"), None);

        assert_eq!(to_niri_shortcut("Alt+S").as_deref(), Some("Alt+S"));
        assert_eq!(
            to_niri_shortcut("Ctrl+Shift+T").as_deref(),
            Some("Ctrl+Shift+T")
        );
        assert_eq!(to_niri_shortcut("Alt+`").as_deref(), Some("Alt+Grave"));

        assert_eq!(
            to_hyprland_bind("Ctrl+Shift+T"),
            Some(("CTRL SHIFT".to_string(), "T".to_string()))
        );
        assert_eq!(to_sway_i3_shortcut("Alt+S").as_deref(), Some("Mod1+s"));
    }

    #[test]
    fn parses_and_formats_gsettings_lists() {
        let parsed = parse_gsettings_str_list("['/org/a/', '/org/b/']");
        assert_eq!(parsed, vec!["/org/a/", "/org/b/"]);
        assert_eq!(format_gsettings_str_list(&parsed), "['/org/a/', '/org/b/']");
        assert!(parse_gsettings_str_list("@as []").is_empty());
        assert_eq!(format_gsettings_str_list(&[]), "[]");
    }

    #[test]
    fn patches_and_cleanly_removes_niri_inline_binds() {
        let orig =
            "input {\n    keyboard {}\n}\n\nbinds {\n    Mod+T { spawn \"alacritty\"; }\n}\n";
        let patched = patch_niri_config(orig, Some("Alt+S"), Some("Alt+Q"), "quick-translate-vn")
            .expect("should patch inside existing binds");

        assert!(patched.contains("Mod+T { spawn \"alacritty\"; }"));
        assert!(patched.contains("Alt+S { spawn \"quick-translate-vn\" \"--ocr\"; }"));
        assert!(patched.contains("Alt+Q { spawn \"quick-translate-vn\" \"--translate\"; }"));
        assert_eq!(patched.matches("binds {").count(), 1);

        let cleaned =
            remove_marked_block(&patched, KDL_BEGIN, KDL_END).expect("should remove marked block");
        assert_eq!(cleaned, orig);
    }

    #[test]
    fn patches_and_cleanly_removes_niri_without_existing_binds() {
        let orig = "input {\n    keyboard {}\n}\n";
        let patched = patch_niri_config(orig, Some("Alt+S"), None, "quick-translate-vn")
            .expect("should append binds block");
        assert!(patched.contains("// BEGIN QuickTranslateVN\nbinds {\n"));

        let cleaned = remove_marked_block(&patched, KDL_BEGIN, KDL_END)
            .expect("should remove appended block");
        assert_eq!(cleaned, orig);
    }

    #[test]
    fn skips_niri_patch_when_manual_bind_already_exists() {
        let orig = "binds {\n    Alt+S { spawn \"quick-translate-vn\" \"--ocr\"; }\n}\n";
        assert!(
            patch_niri_config(orig, Some("Alt+S"), Some("Alt+Q"), "quick-translate-vn").is_none()
        );
    }

    #[test]
    fn patches_and_cleanly_removes_hash_wm_configs() {
        let orig = "bind = SUPER, Return, exec, foot\n";
        let lines = vec![
            "bind = ALT, S, exec, quick-translate-vn --ocr".to_string(),
            "bind = ALT, Q, exec, quick-translate-vn --translate".to_string(),
        ];
        let patched = patch_hash_wm_config(orig, &lines).expect("should append block");
        assert!(patched.contains("# BEGIN QuickTranslateVN"));
        let cleaned =
            remove_marked_block(&patched, HASH_BEGIN, HASH_END).expect("should remove block");
        assert_eq!(cleaned, orig);
    }
}
