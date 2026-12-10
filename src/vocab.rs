//! Concise Markdown vocabulary notebook (`QuickTranslateVN_Vocab.md`).
//! Defaults to the application's own installation folder (`<app_dir>/QuickTranslateVN_Vocab.md`),
//! with seamless relocation from the Popup UI or System Tray.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use crate::platform::app_config_dir;
use crate::translator::TranslationResult;

pub const VOCAB_FILENAME: &str = "QuickTranslateVN_Vocab.md";
const VOCAB_HEADER: &str = "# 📒 Sổ Tay Từ Vựng — QuickTranslateVN\n\n> Ghi chú nhanh các từ và cụm từ đã tra (tự động lưu ngắn gọn theo ngày).\n";

/// Checks if a directory can hold user files (handles read-only system dirs like `/usr/bin` or `C:\Program Files`).
fn is_dir_writable(dir: &Path) -> bool {
    let existing = dir.join(VOCAB_FILENAME);
    if existing.is_file() {
        return OpenOptions::new().append(true).open(&existing).is_ok();
    }
    let probe = dir.join(".qtvn_write_probe.tmp");
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Returns `<app_exe_dir>/QuickTranslateVN_Vocab.md` when writable (standard per-user install or portable folder),
/// falling back to `app_config_dir()` only if installed inside a read-only system directory.
pub fn default_vocab_note_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            if is_dir_writable(exe_dir) {
                return Some(exe_dir.join(VOCAB_FILENAME));
            }
        }
    }
    app_config_dir().map(|d| d.join(VOCAB_FILENAME))
}

/// Resolves the effective `.md` note path from user settings, falling back to `default_vocab_note_path()`.
pub fn resolve_vocab_note_path(configured: &str) -> Option<PathBuf> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_dir() {
            return Some(p.join(VOCAB_FILENAME));
        }
        return Some(p);
    }
    default_vocab_note_path()
}

pub fn display_vocab_short_path(configured: &str) -> String {
    let Some(path) = resolve_vocab_note_path(configured) else {
        return VOCAB_FILENAME.to_string();
    };
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| VOCAB_FILENAME.to_string());
    if let Some(parent_name) = path.parent().and_then(|p| p.file_name()) {
        format!("{}/{}", parent_name.to_string_lossy(), file_name)
    } else {
        file_name
    }
}

pub fn display_vocab_full_path(configured: &str) -> String {
    resolve_vocab_note_path(configured)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| VOCAB_FILENAME.to_string())
}

pub fn ensure_vocab_file_exists(configured: &str) -> Result<PathBuf, String> {
    let path = resolve_vocab_note_path(configured)
        .ok_or_else(|| "Không xác định được thư mục lưu sổ tay từ vựng".to_string())?;
    ensure_vocab_file_at(&path)?;
    Ok(path)
}

fn ensure_vocab_file_at(path: &Path) -> Result<(), String> {
    if path.is_file() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Lỗi tạo thư mục: {}", e))?;
    }
    fs::write(path, VOCAB_HEADER).map_err(|e| format!("Không thể tạo file Markdown: {}", e))
}

/// Migrates existing vocabulary entries when the user picks a new `.md` location (if the new file doesn't exist yet).
pub fn relocate_vocab_file(old_configured: &str, new_path_str: &str) -> Result<PathBuf, String> {
    let old_opt = resolve_vocab_note_path(old_configured);
    let new_path = resolve_vocab_note_path(new_path_str)
        .ok_or_else(|| "Đường dẫn mới không hợp lệ".to_string())?;

    if let Some(parent) = new_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Lỗi tạo thư mục: {}", e))?;
    }

    if let Some(old_path) = old_opt {
        if old_path != new_path && old_path.is_file() && !new_path.exists() {
            let _ = fs::copy(&old_path, &new_path);
        }
    }

    ensure_vocab_file_at(&new_path)?;
    Ok(new_path)
}

/// Opens the Markdown vocabulary notebook using the OS default application.
pub fn open_vocab_note_in_os(configured: &str) -> Result<(), String> {
    let path = ensure_vocab_file_exists(configured)?;
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("cmd")
            .args(["/C", "start", "", &path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Opens a native OS "Save As" dialog for selecting the `.md` vocabulary note file location.
pub fn pick_vocab_note_path_dialog(current: &str, owner_hwnd: isize) -> Option<String> {
    let initial = resolve_vocab_note_path(current).unwrap_or_else(|| PathBuf::from(VOCAB_FILENAME));

    #[cfg(target_os = "windows")]
    {
        use std::mem::zeroed;
        use std::ptr::null_mut;
        use windows_sys::Win32::UI::Controls::Dialogs::{
            GetSaveFileNameW, OFN_EXPLORER, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
            OPENFILENAMEW,
        };
        let _ = owner_hwnd;

        let mut file_buf = vec![0u16; 1024];
        let initial_wide: Vec<u16> = initial.to_string_lossy().encode_utf16().collect();
        let copy_len = initial_wide.len().min(file_buf.len() - 1);
        file_buf[..copy_len].copy_from_slice(&initial_wide[..copy_len]);

        let filter: Vec<u16> = "Markdown (*.md)\0*.md\0All Files (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
        let title: Vec<u16> = "Chọn nơi lưu sổ tay từ vựng (.md)\0"
            .encode_utf16()
            .collect();
        let def_ext: Vec<u16> = "md\0".encode_utf16().collect();

        let init_dir_wide: Vec<u16> = initial
            .parent()
            .map(|p| {
                p.to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect()
            })
            .unwrap_or_else(|| vec![0]);

        unsafe {
            let mut ofn: OPENFILENAMEW = zeroed();
            ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
            ofn.hwndOwner = null_mut();
            ofn.lpstrFilter = filter.as_ptr();
            ofn.lpstrFile = file_buf.as_mut_ptr();
            ofn.nMaxFile = file_buf.len() as u32;
            ofn.lpstrInitialDir = init_dir_wide.as_ptr();
            ofn.lpstrTitle = title.as_ptr();
            ofn.lpstrDefExt = def_ext.as_ptr();
            ofn.Flags = OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR;

            if GetSaveFileNameW(&mut ofn) != 0 {
                let len = file_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(file_buf.len());
                let chosen = String::from_utf16_lossy(&file_buf[..len])
                    .trim()
                    .to_string();
                if !chosen.is_empty() {
                    return Some(chosen);
                }
            }
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        let _ = owner_hwnd;
        let dir = initial
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| "~".to_string());
        let name = initial
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| VOCAB_FILENAME.to_string());
        let script = format!(
            "POSIX path of (choose file name with prompt \"Chọn nơi lưu sổ tay từ vựng (.md)\" default location POSIX file \"{}\" default name \"{}\")",
            dir.replace('"', "\\\""),
            name.replace('"', "\\\"")
        );
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !p.is_empty() {
                return Some(p);
            }
        }
        None
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = owner_hwnd;
        let file_name = initial
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| VOCAB_FILENAME.to_string());

        #[cfg(target_os = "linux")]
        if let Some(chosen) = crate::linux_portal::portal_save_file_dialog(
            "Chọn nơi lưu sổ tay từ vựng (.md)",
            &file_name,
            initial.parent(),
        ) {
            return Some(chosen);
        }

        let init_str = initial.to_string_lossy().to_string();
        let candidates: [(&str, &[&str]); 3] = [
            (
                "zenity",
                &[
                    "--file-selection",
                    "--save",
                    "--confirm-overwrite",
                    "--title=Chọn nơi lưu sổ tay từ vựng (.md)",
                    "--filename",
                    &init_str,
                ],
            ),
            (
                "kdialog",
                &[
                    "--getsavefilename",
                    &init_str,
                    "*.md|Markdown (*.md)",
                    "--title",
                    "Chọn nơi lưu sổ tay từ vựng (.md)",
                ],
            ),
            (
                "yad",
                &[
                    "--file",
                    "--save",
                    "--confirm-overwrite",
                    "--title=Chọn nơi lưu sổ tay từ vựng (.md)",
                    "--filename",
                    &init_str,
                ],
            ),
        ];

        for (bin, args) in candidates {
            if let Ok(out) = Command::new(bin).args(args).output() {
                if out.status.success() {
                    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !p.is_empty() {
                        return Some(p);
                    }
                    return None;
                }
            }
        }
        None
    }
}

/// Checks whether `original_text` is already saved in the configured `.md` file.
pub fn is_entry_saved(configured: &str, original_text: &str) -> bool {
    let Some(path) = resolve_vocab_note_path(configured) else {
        return false;
    };
    is_entry_saved_at(&path, original_text)
}

fn is_entry_saved_at(path: &Path, original_text: &str) -> bool {
    let term = collapse_single_line(original_text, 120);
    if term.is_empty() {
        return false;
    }
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };
    let needle = format!("- **{}**", term.to_lowercase());
    content
        .lines()
        .any(|line| line.trim().to_lowercase().starts_with(&needle))
}

/// Appends a concise single-line Markdown bullet under today's date (`## YYYY-MM-DD`).
/// Returns `Ok(true)` if added, or `Ok(false)` if the term was already saved.
pub fn append_vocab_note(configured: &str, res: &TranslationResult) -> Result<bool, String> {
    let path = ensure_vocab_file_exists(configured)?;
    append_vocab_note_at(&path, res, &today_ymd())
}

fn append_vocab_note_at(
    path: &Path,
    res: &TranslationResult,
    date_ymd: &str,
) -> Result<bool, String> {
    ensure_vocab_file_at(path)?;

    let term = collapse_single_line(&res.original_text, 120);
    if term.is_empty() {
        return Err("Không có từ vựng để lưu".to_string());
    }
    if is_entry_saved_at(path, &term) {
        return Ok(false);
    }

    let entry_line = format_concise_entry(res, &term);
    let existing = fs::read_to_string(path).unwrap_or_default();
    let date_heading = format!("## {}", date_ymd);
    let needs_heading = !existing.lines().any(|l| l.trim() == date_heading);

    let mut file = OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|e| format!("Không thể ghi vào file Markdown: {}", e))?;

    if !existing.is_empty() && !existing.ends_with('\n') {
        writeln!(file).map_err(|e| e.to_string())?;
    }
    if needs_heading {
        writeln!(file, "\n{}", date_heading).map_err(|e| e.to_string())?;
    }
    writeln!(file, "{}", entry_line).map_err(|e| e.to_string())?;
    Ok(true)
}

fn format_concise_entry(res: &TranslationResult, clean_term: &str) -> String {
    let meaning = collapse_single_line(&res.translated_text, 160);
    let mut line = format!("- **{}**", clean_term);

    if let Some(phon) = &res.phonetic {
        let p = collapse_single_line(phon, 60);
        if !p.is_empty() {
            line.push_str(&format!(" `/{}/`", p));
        }
    }

    let pos_hint = res
        .dict
        .first()
        .map(|d| d.pos.trim())
        .filter(|p| !p.is_empty());

    if let Some(pos) = pos_hint {
        line.push_str(&format!(" — *({})* {}", pos, meaning));
    } else {
        line.push_str(&format!(" — {}", meaning));
    }
    line
}

fn collapse_single_line(raw: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_chars + 4));
    let mut prev_ws = true;
    let mut count = 0usize;
    let mut truncated = false;

    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                if count + 1 >= max_chars {
                    truncated = true;
                    break;
                }
                out.push(' ');
                count += 1;
                prev_ws = true;
            }
        } else {
            if count + 1 >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
            prev_ws = false;
        }
    }

    let trimmed = out.trim_end();
    if truncated {
        format!("{}...", trimmed)
    } else {
        trimmed.to_string()
    }
}

fn today_ymd() -> String {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut st: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut st);
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let z = secs.div_euclid(86_400) + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = (yoe as i64) + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = y + if m <= 2 { 1 } else { 0 };
        format!("{:04}-{:02}-{:02}", year, m, d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator::DictEntry;

    #[test]
    fn default_vocab_path_uses_app_directory() {
        let resolved = resolve_vocab_note_path("").expect("should resolve default vocab path");
        assert_eq!(
            resolved.file_name().and_then(|s| s.to_str()),
            Some(VOCAB_FILENAME)
        );
    }

    #[test]
    fn saves_concise_markdown_and_deduplicates() {
        let tmp = std::env::temp_dir().join(format!("qtvn_vocab_test_{}.md", std::process::id()));
        let _ = fs::remove_file(&tmp);

        let sample = TranslationResult {
            original_text: "resilient".to_string(),
            translated_text: "bền bỉ, có khả năng phục hồi nhanh".to_string(),
            source_lang: "en".to_string(),
            target_lang: "vi".to_string(),
            phonetic: Some("rɪˈzɪliənt".to_string()),
            dict: vec![DictEntry {
                pos: "tính từ".to_string(),
                meanings: vec!["bền bỉ".to_string()],
            }],
            elapsed_ms: 85,
            from_cache: false,
            is_offline: false,
        };

        assert!(append_vocab_note_at(&tmp, &sample, "2026-12-09").unwrap());
        assert!(!append_vocab_note_at(&tmp, &sample, "2026-12-09").unwrap());
        assert!(is_entry_saved_at(&tmp, "Resilient"));

        let md = fs::read_to_string(&tmp).unwrap();
        assert!(md.contains("## 2026-12-09"));
        assert!(md.contains(
            "- **resilient** `/rɪˈzɪliənt/` — *(tính từ)* bền bỉ, có khả năng phục hồi nhanh"
        ));
        let _ = fs::remove_file(&tmp);
    }
}
