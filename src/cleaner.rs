//! Text normalization, smart PDF broken-line repair, and fast O(1) Vietnamese detection.

const SENTENCE_ENDINGS: &[char] = &['.', '!', '?', ':', ';', '”', '"', ')', ']'];

/// Repairs broken lines and hyphenated line-wraps copied from multi-column PDFs.
pub fn clean_text(raw: &str, clean_pdf_breaks: bool) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Fast path: avoid 5 heap allocations when no PDF Unicode ligatures (U+FB00..U+FB04) exist
    let normalized = if trimmed
        .chars()
        .any(|c| matches!(c, '\u{FB00}'..='\u{FB04}'))
    {
        let mut s = String::with_capacity(trimmed.len() + 8);
        for c in trimmed.chars() {
            match c {
                'ﬀ' => s.push_str("ff"),
                'ﬁ' => s.push_str("fi"),
                'ﬂ' => s.push_str("fl"),
                'ﬃ' => s.push_str("ffi"),
                'ﬄ' => s.push_str("ffl"),
                _ => s.push(c),
            }
        }
        s
    } else {
        trimmed.to_string()
    };

    if !clean_pdf_breaks || !normalized.contains('\n') {
        return normalized;
    }

    let lines: Vec<&str> = normalized.lines().collect();
    if lines.len() <= 1 {
        return normalized;
    }

    let mut out = String::with_capacity(normalized.len());
    for (i, raw_line) in lines.iter().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            if !out.is_empty() && !out.ends_with("\n\n") {
                out.push_str("\n\n");
            }
            continue;
        }

        // Rejoin PDF end-of-line word hyphenation: "transla-\ntion" -> "translation"
        if line.ends_with('-') && i + 1 < lines.len() {
            let next_trim = lines[i + 1].trim();
            let first_next = next_trim.chars().next();
            let prev_alpha = line.chars().rev().nth(1).is_some_and(|c| c.is_alphabetic());
            if prev_alpha && first_next.is_some_and(|c| c.is_lowercase()) {
                out.push_str(&line[..line.len() - 1]);
                continue;
            }
        }

        out.push_str(line);

        if i + 1 < lines.len() {
            let next = lines[i + 1].trim();
            if next.is_empty() {
                continue;
            }

            let is_bullet = next.starts_with("- ")
                || next.starts_with("• ")
                || next.starts_with("* ")
                || (next.len() > 2
                    && next.as_bytes()[0].is_ascii_digit()
                    && matches!(next.as_bytes()[1], b'.' | b')'));

            let ends_sentence = line
                .chars()
                .last()
                .is_some_and(|c| SENTENCE_ENDINGS.contains(&c));
            let next_starts_upper = next.chars().next().is_some_and(|c| c.is_uppercase());

            if is_bullet || (ends_sentence && next_starts_upper && line.chars().count() < 45) {
                out.push('\n');
            } else {
                out.push(' ');
            }
        }
    }

    collapse_spaces(out.trim())
}

fn collapse_spaces(s: &str) -> String {
    let mut res = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch == ' ' || ch == '\t' {
            if !prev_space {
                res.push(' ');
                prev_space = true;
            }
        } else {
            prev_space = false;
            res.push(ch);
        }
    }
    res
}

#[inline]
const fn is_vietnamese_diacritic(c: char) -> bool {
    matches!(
        c,
        'ă' | 'â'
            | 'đ'
            | 'ê'
            | 'ô'
            | 'ơ'
            | 'ư'
            | 'Ă'
            | 'Â'
            | 'Đ'
            | 'Ê'
            | 'Ô'
            | 'Ơ'
            | 'Ư'
            | 'á'
            | 'à'
            | 'ả'
            | 'ã'
            | 'ạ'
            | 'ấ'
            | 'ầ'
            | 'ẩ'
            | 'ẫ'
            | 'ậ'
            | 'ắ'
            | 'ằ'
            | 'ẳ'
            | 'ẵ'
            | 'ặ'
            | 'é'
            | 'è'
            | 'ẻ'
            | 'ẽ'
            | 'ẹ'
            | 'ế'
            | 'ề'
            | 'ể'
            | 'ễ'
            | 'ệ'
            | 'í'
            | 'ì'
            | 'ỉ'
            | 'ĩ'
            | 'ị'
            | 'ó'
            | 'ò'
            | 'ỏ'
            | 'õ'
            | 'ọ'
            | 'ố'
            | 'ồ'
            | 'ổ'
            | 'ỗ'
            | 'ộ'
            | 'ớ'
            | 'ờ'
            | 'ở'
            | 'ỡ'
            | 'ợ'
            | 'ú'
            | 'ù'
            | 'ủ'
            | 'ũ'
            | 'ụ'
            | 'ứ'
            | 'ừ'
            | 'ử'
            | 'ữ'
            | 'ự'
            | 'ý'
            | 'ỳ'
            | 'ỷ'
            | 'ỹ'
            | 'ỵ'
            | 'Á'
            | 'À'
            | 'Ả'
            | 'Ã'
            | 'Ạ'
            | 'Ấ'
            | 'Ầ'
            | 'Ẩ'
            | 'Ẫ'
            | 'Ậ'
            | 'Ắ'
            | 'Ằ'
            | 'Ẳ'
            | 'Ẵ'
            | 'Ặ'
            | 'É'
            | 'È'
            | 'Ẻ'
            | 'Ẽ'
            | 'Ẹ'
            | 'Ế'
            | 'Ề'
            | 'Ể'
            | 'Ễ'
            | 'Ệ'
            | 'Í'
            | 'Ì'
            | 'Ỉ'
            | 'Ĩ'
            | 'Ị'
            | 'Ó'
            | 'Ò'
            | 'Ỏ'
            | 'Õ'
            | 'Ọ'
            | 'Ố'
            | 'Ồ'
            | 'Ổ'
            | 'Ỗ'
            | 'Ộ'
            | 'Ớ'
            | 'Ờ'
            | 'Ở'
            | 'Ỡ'
            | 'Ợ'
            | 'Ú'
            | 'Ù'
            | 'Ủ'
            | 'Ũ'
            | 'Ụ'
            | 'Ứ'
            | 'Ừ'
            | 'Ử'
            | 'Ữ'
            | 'Ự'
            | 'Ý'
            | 'Ỳ'
            | 'Ỷ'
            | 'Ỹ'
            | 'Ỵ'
    )
}

/// Detects characteristic Vietnamese diacritics in O(n) single pass so we can auto-flip VI <-> EN.
pub fn looks_like_vietnamese(text: &str) -> bool {
    let mut vn_count = 0usize;
    let mut char_len = 0usize;
    for c in text.chars() {
        char_len += 1;
        if is_vietnamese_diacritic(c) {
            vn_count += 1;
            if vn_count >= 2 {
                return true;
            }
        }
    }
    vn_count >= 1 && char_len <= 14
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_pdf_hyphen_and_line_wrap() {
        let raw = "System-wide transla-\ntion works seamlessly\nacross desktop apps.";
        assert_eq!(
            clean_text(raw, true),
            "System-wide translation works seamlessly across desktop apps."
        );
    }

    #[test]
    fn preserves_bullet_items() {
        let raw = "Key points:\n- First item\n- Second item";
        assert_eq!(
            clean_text(raw, true),
            "Key points:\n- First item\n- Second item"
        );
    }

    #[test]
    fn detects_vietnamese_accurately() {
        assert!(looks_like_vietnamese("Xin chào bạn"));
        assert!(looks_like_vietnamese("đồng bộ"));
        assert!(looks_like_vietnamese("Đang xử lý"));
        assert!(!looks_like_vietnamese("Instant translation tool"));
    }
}
