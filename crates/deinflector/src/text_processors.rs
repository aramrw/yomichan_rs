//! General-purpose text processors shared across multiple languages
//! (capitalization, diacritic removal, and CJK radical normalization).

use unicode_normalization::UnicodeNormalization;

use crate::{
    cjk_utils::{is_code_point_in_ranges, CJK_RADICALS_RANGES},
    language_d::{TextProcessor, TextProcessorSetting},
};

/// Standard boolean option list (`[false, true]`) used by toggleable text processors.
pub const BASIC_TEXT_PROCESSOR_OPTIONS: &[TextProcessorSetting] = &[
    TextProcessorSetting::Bool(false),
    TextProcessorSetting::Bool(true),
];

fn remove_alphabetic_diacritics(text: &str, setting: TextProcessorSetting) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        text.nfd()
            .filter(|&c| !('\u{0300}'..='\u{036f}').contains(&c))
            .collect()
    } else {
        text.to_string()
    }
}

/// Helper function for [`DECAPITALIZE`] that lowercases `text` when enabled.
pub fn decapitalize_helper(text: &str, setting: TextProcessorSetting) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        text.to_lowercase()
    } else {
        text.to_string()
    }
}

/// Text processor that converts all characters to lowercase.
pub const DECAPITALIZE: TextProcessor = TextProcessor {
    name: "Decapitalize Text",
    description: "CAPITALIZED TEXT → capitalized text",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: decapitalize_helper,
};

/// Helper function for [`CAPITALIZE_FIRST_LETTER`] that uppercases the first ASCII byte when enabled.
pub fn capitalize_first_letter_helper(text: &str, setting: TextProcessorSetting) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        let mut str = text.to_owned();
        if let Some(r) = str.get_mut(0..1) {
            r.make_ascii_uppercase();
            return str;
        }
    }
    text.to_owned()
}

/// Text processor that capitalizes the first letter of the input text.
pub const CAPITALIZE_FIRST_LETTER: TextProcessor = TextProcessor {
    name: "Capitalize First Letter",
    description: "lowercase text → Lowercase text",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: capitalize_first_letter_helper,
};

/// Text processor that strips combining diacritical marks (`U+0300..=U+036F`) via NFD normalization.
pub const REMOVE_ALPHABETIC_DIACRITICS: TextProcessor = TextProcessor {
    name: "Remove Alphabetic Diacritics",
    description: "ἄήé → αηe",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: remove_alphabetic_diacritics,
};

/// Normalizes CJK radical and stroke characters in `text` to standard ideographs using NFKD.
pub fn normalize_radicals(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let code_point = c as u32;
        if is_code_point_in_ranges(code_point, &CJK_RADICALS_RANGES) {
            out.extend(c.nfkd());
        } else {
            out.push(c);
        }
    }
    out
}

fn normalize_radical_characters_helper(text: &str, setting: TextProcessorSetting) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        return normalize_radicals(text);
    }
    text.to_owned()
}

/// Text processor that normalizes CJK radical characters (e.g. `⼀` → `一`).
pub const NORMALIZE_RADICAL_CHARACTERS: TextProcessor = TextProcessor {
    name: "Normalize radical characters",
    description: "⼀ → 一 (U+2F00 → U+4E00)",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: normalize_radical_characters_helper,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_alphabetic_diacritics_without_allocating_regex() {
        assert_eq!(
            remove_alphabetic_diacritics("ἄήé café Árbol", TextProcessorSetting::Bool(true)),
            "αηe cafe Arbol"
        );
        assert_eq!(
            remove_alphabetic_diacritics("café", TextProcessorSetting::Bool(false)),
            "café"
        );
    }

    #[test]
    fn normalizes_kangxi_radicals_preserving_ascii_and_kanji() {
        assert_eq!(normalize_radicals("⼀日abc⽂"), "一日abc文");
        assert_eq!(normalize_radicals("日本語"), "日本語");
    }
}
