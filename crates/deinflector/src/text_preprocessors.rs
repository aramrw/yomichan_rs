//! Built-in text preprocessors for normalizing Japanese and German input text
//! before dictionary lookup.

use crate::{
    ja::japanese::{
        collapse_emphatic_sequences, convert_alphanumeric_to_fullwidth,
        convert_fullwidth_alphanumeric_to_normal, convert_halfwidth_kana_to_fullwidth,
        convert_hiragana_to_katakana, convert_katakana_to_hiragana,
        normalize_cjk_compatibility_characters, normalize_combining_characters,
    },
    language_d::{
        BidirectionalConversionPreProcessor, BidirectionalPreProcessorOptions, TextProcessor,
        TextProcessorSetting,
    },
    text_processors::BASIC_TEXT_PROCESSOR_OPTIONS,
    wanakana::convert_alphabetic_to_kana,
};

use kanji_processor::convert_variants;

fn convert_half_width_characters_helper(text: &str, setting: TextProcessorSetting) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        return convert_halfwidth_kana_to_fullwidth(text);
    }
    text.to_owned()
}

/// Preprocessor that converts halfwidth katakana to fullwidth (`ﾖﾐﾁｬﾝ` → `ヨミチャン`).
pub const CONVERT_HALF_WIDTH_CHARACTERS: TextProcessor = TextProcessor {
    name: "Convert Half Width Characters to Full Width",
    description: "ﾖﾐﾁｬﾝ → ヨミチャン",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: convert_half_width_characters_helper,
};

/// Helper function for [`ALPHABETIC_TO_HIRAGANA`] that converts romaji to hiragana when enabled.
pub fn alphabetic_to_hiragana_helper(text: &str, setting: TextProcessorSetting) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        return convert_alphabetic_to_kana(text);
    }
    text.to_owned()
}

/// Preprocessor that converts alphabetic characters (romaji) to hiragana (`yomichan` → `よみちゃん`).
pub const ALPHABETIC_TO_HIRAGANA: TextProcessor = TextProcessor {
    name: "Convert Alphabetic Characters to Hiragana",
    description: "yomichan → よみちゃん",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: alphabetic_to_hiragana_helper,
};

fn process_alphanumeric_width_variants(s: &str, setting: TextProcessorSetting) -> String {
    match setting {
        TextProcessorSetting::BiDirectional(opt) => match opt {
            BidirectionalPreProcessorOptions::Off => s.to_string(),
            BidirectionalPreProcessorOptions::Direct => convert_fullwidth_alphanumeric_to_normal(s),
            BidirectionalPreProcessorOptions::Inverse => convert_alphanumeric_to_fullwidth(s),
        },
        _ => s.to_string(),
    }
}

/// Bidirectional preprocessor converting between fullwidth and normal ASCII alphanumeric characters.
pub const ALPHANUMERIC_WIDTH_VARIANTS: BidirectionalConversionPreProcessor =
    BidirectionalConversionPreProcessor {
        name: "Convert Between Alphabetic Width Variants",
        description: "ｙｏｍｉｔａｎ → yomitan and vice versa",
        options: &[
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Off),
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Direct),
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Inverse),
        ],
        process: process_alphanumeric_width_variants,
    };

fn process_hiragana_to_katakana(s: &str, setting: TextProcessorSetting) -> String {
    match setting {
        TextProcessorSetting::BiDirectional(opt) => match opt {
            BidirectionalPreProcessorOptions::Off => s.to_string(),
            BidirectionalPreProcessorOptions::Direct => convert_hiragana_to_katakana(s),
            BidirectionalPreProcessorOptions::Inverse => convert_katakana_to_hiragana(s, false),
        },
        _ => s.to_string(),
    }
}

/// Bidirectional preprocessor converting between hiragana and katakana.
pub const CONVERT_HIRAGANA_TO_KATAKANA: BidirectionalConversionPreProcessor =
    BidirectionalConversionPreProcessor {
        name: "Convert Hiragana to Katakana",
        description: "よみちゃん → ヨミチャン and vice versa",
        options: &[
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Off),
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Direct),
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Inverse),
        ],
        process: process_hiragana_to_katakana,
    };

fn collapse_emphatic_sequences_helper(text: &str, setting: TextProcessorSetting) -> String {
    let text = text.to_owned();
    match setting {
        TextProcessorSetting::Emphatic(collapse_emphatic, collapse_emphatic_full) => {
            if collapse_emphatic {
                collapse_emphatic_sequences(&text, collapse_emphatic_full)
            } else {
                text
            }
        }
        _ => unreachable!("you should not pass anything other than `TextProcessorSetting::Emphatic(bool, bool)` to `fn collapse_emphatic_sequences_helper`"),
    }
}

/// Preprocessor that collapses emphatic prolonged/geminated character sequences (e.g. `すっっごーーい`).
pub const COLLAPSE_EMPHATIC_SEQUENCES: TextProcessor = TextProcessor {
    name: "Collapse Emphatic Character Sequences",
    description: "すっっごーーい → すっごーい / すごい",
    options: &[
        TextProcessorSetting::Emphatic(false, false),
        TextProcessorSetting::Emphatic(true, false),
        TextProcessorSetting::Emphatic(true, true),
    ],
    process: collapse_emphatic_sequences_helper,
};

fn normalize_combining_characters_helper(text: &str, setting: TextProcessorSetting) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        return normalize_combining_characters(text);
    }
    text.to_owned()
}

/// Preprocessor that normalizes combining dakuten/handakuten marks into precomposed characters.
pub const NORMALIZE_COMBINING_CHARACTERS: TextProcessor = TextProcessor {
    name: "Normalize Combining Characters",
    description: "ド → ド (U+30C8 U+3099 → U+30C9)",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: normalize_combining_characters_helper,
};

fn normalize_cjk_compatibility_characters_helper(
    text: &str,
    setting: TextProcessorSetting,
) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        return normalize_cjk_compatibility_characters(text);
    }
    text.to_owned()
}

/// Preprocessor that normalizes CJK compatibility characters (e.g. `㌀` → `アパート`).
pub const NORMALIZE_CJK_COMPATIBILITY_CHARACTERS: TextProcessor = TextProcessor {
    name: "Normalize CJK Compatibility Characters",
    description: "㌀ → アパート",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: normalize_cjk_compatibility_characters_helper,
};

fn standardize_kanji_helper(text: &str, setting: TextProcessorSetting) -> String {
    if matches!(setting, TextProcessorSetting::Bool(true)) {
        return convert_variants(text);
    }
    text.to_owned()
}

/// Preprocessor that converts archaic/kyujitai kanji variants to their modern standard forms (`萬` → `万`).
pub const STANDARDIZE_KANJI: TextProcessor = TextProcessor {
    name: "Convert kanji variants to their modern standard form",
    description: "萬 → 万",
    options: BASIC_TEXT_PROCESSOR_OPTIONS,
    process: standardize_kanji_helper,
};

fn process_eszett(s: &str, setting: TextProcessorSetting) -> String {
    match setting {
        TextProcessorSetting::BiDirectional(opt) => match opt {
            BidirectionalPreProcessorOptions::Off => s.to_string(),
            BidirectionalPreProcessorOptions::Direct => {
                s.replace('ẞ', "SS").replace('ß', "ss")
            }
            BidirectionalPreProcessorOptions::Inverse => {
                s.replace("SS", "ẞ").replace("ss", "ß")
            }
        },
        _ => s.to_string(),
    }
}

/// Bidirectional German preprocessor converting between `ß`/`ẞ` and `ss`/`SS`.
pub const ESZETT_PREPROCESSOR: BidirectionalConversionPreProcessor =
    BidirectionalConversionPreProcessor {
        name: "Convert \"ß\" to \"ss\"",
        description: "ß → ss, ẞ → SS and vice versa",
        options: &[
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Off),
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Direct),
            TextProcessorSetting::BiDirectional(BidirectionalPreProcessorOptions::Inverse),
        ],
        process: process_eszett,
    };
