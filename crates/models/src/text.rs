/// Maximum number of characters sliced from a byte offset during hover/offset lookups.
pub const DEFAULT_MAX_HOVER_SCAN_CHARS: usize = 48;

/// Safely slices `text` starting from the UTF-8 character containing `byte_offset`,
/// capped to `max_chars` characters for low-latency hover lookup.
///
/// Returns `(char_start_byte_offset, slice)` or `None` if `text` is empty or `byte_offset`
/// is out of bounds.
pub fn slice_from_byte_offset(
    text: &str,
    byte_offset: usize,
    max_chars: usize,
) -> Option<(usize, &str)> {
    if text.is_empty() || byte_offset >= text.len() {
        return None;
    }

    let mut char_start = 0;
    for (idx, _) in text.char_indices() {
        if idx <= byte_offset {
            char_start = idx;
        } else {
            break;
        }
    }

    let rest = &text[char_start..];
    let end = rest
        .char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(rest.len());

    Some((char_start, &rest[..end]))
}

fn is_cjk_or_kana(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{30FF}' // Hiragana & Katakana
            | '\u{31F0}'..='\u{31FF}'
            | '\u{3400}'..='\u{4DBF}' // CJK Ext A
            | '\u{4E00}'..='\u{9FFF}' // CJK Unified
            | '\u{AC00}'..='\u{D7AF}' // Hangul
            | '\u{F900}'..='\u{FAFF}' // CJK Compatibility
            | '\u{FF65}'..='\u{FF9F}' // Halfwidth Katakana
    )
}

/// Snaps a mid-word UTF-8 byte offset back to the start of the word for non-CJK
/// spaced-script words (e.g., hovering `'i'` in `"Die"` snaps to `'D'`), while preserving
/// exact character offsets for Japanese/Chinese/Korean scripts.
pub fn snap_byte_offset_to_word_start(text: &str, byte_offset: usize) -> usize {
    if text.is_empty() || byte_offset >= text.len() {
        return byte_offset;
    }

    let mut char_start = 0usize;
    for (idx, _) in text.char_indices() {
        if idx <= byte_offset {
            char_start = idx;
        } else {
            break;
        }
    }

    let Some(ch) = text[char_start..].chars().next() else {
        return char_start;
    };
    if !ch.is_alphanumeric() || is_cjk_or_kana(ch) {
        return char_start;
    }

    let mut word_start = char_start;
    for (idx, prev) in text[..char_start].char_indices().rev() {
        if prev.is_alphanumeric() && !is_cjk_or_kana(prev) {
            word_start = idx;
        } else {
            break;
        }
    }
    word_start
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_snaps_mid_utf8_char_and_bounds() {
        let s = "日本語テスト";
        assert_eq!(slice_from_byte_offset(s, 0, 48), Some((0, "日本語テスト")));
        assert_eq!(slice_from_byte_offset(s, 1, 48), Some((0, "日本語テスト")));
        assert_eq!(slice_from_byte_offset(s, 4, 48), Some((3, "本語テスト")));
        assert_eq!(slice_from_byte_offset(s, 6, 48), Some((6, "語テスト")));
        assert_eq!(slice_from_byte_offset(s, s.len(), 48), None);
        assert_eq!(slice_from_byte_offset("", 0, 48), None);
    }

    #[test]
    fn slice_caps_length_to_max_chars() {
        let long = "あ".repeat(100);
        let (start, slice) = slice_from_byte_offset(&long, 0, 48).expect("valid slice");
        assert_eq!(start, 0);
        assert_eq!(slice.chars().count(), 48);
    }

    #[test]
    fn snaps_latin_mid_word_hover_to_word_start_only() {
        let de = "Die erste Ebene zu bewältigen.";
        assert_eq!(snap_byte_offset_to_word_start(de, 1), 0);
        assert_eq!(snap_byte_offset_to_word_start(de, 2), 0);
        let b_idx = de.find("bewältigen").unwrap();
        let l_idx = de.find("ltigen").unwrap();
        assert_eq!(snap_byte_offset_to_word_start(de, l_idx), b_idx);

        let ja = "食べる";
        assert_eq!(snap_byte_offset_to_word_start(ja, 3), 3);
    }
}
