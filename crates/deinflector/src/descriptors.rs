//! Static language descriptors, processor registries, and the global [`LANGUAGE_DESCRIPTOR_MAP`](crate::descriptors::LANGUAGE_DESCRIPTOR_MAP).

use indexmap::IndexMap;
use std::{collections::HashMap, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    de::de_transforms::GERMAN_TRANSFORMS_DESCRIPTOR,
    en::en_transforms::ENGLISH_TRANSFORMS_DESCRIPTOR,
    es::es_transforms::SPANISH_TRANSFORMS_DESCRIPTOR,
    ja::{
        self, ja_transforms::JAPANESE_TRANSFORMS_DESCRIPTOR, japanese::is_string_partially_japanese,
    },
    language_d::{
        AnyTextProcessor, BidirectionalConversionPreProcessor, ReadingNormalizer, TextProcessor,
        TextProcessorWithId,
    },
    text_preprocessors::{
        ALPHABETIC_TO_HIRAGANA, ALPHANUMERIC_WIDTH_VARIANTS, COLLAPSE_EMPHATIC_SEQUENCES,
        CONVERT_HALF_WIDTH_CHARACTERS, CONVERT_HIRAGANA_TO_KATAKANA, ESZETT_PREPROCESSOR,
        NORMALIZE_CJK_COMPATIBILITY_CHARACTERS, NORMALIZE_COMBINING_CHARACTERS, STANDARDIZE_KANJI,
    },
    text_processors::{CAPITALIZE_FIRST_LETTER, DECAPITALIZE, NORMALIZE_RADICAL_CHARACTERS},
    transformer::LanguageTransformDescriptor,
};

/// Splits `text` into Unicode extended grapheme clusters.
pub fn collect_graphemes(text: &str) -> Vec<&str> {
    text.graphemes(true).collect::<Vec<&str>>()
}

type IsTextLookupWorthyFP = fn(text: &str) -> bool;

/// Complete language configuration descriptor, including processors, normalizers, and transforms.
pub struct LanguageDescriptor {
    /// Primary ISO 639-1/639-3 code used by Yomitan (e.g. `"ja"`, `"yue"`).
    pub iso: &'static str,
    /// ISO 639-3 three-letter code (e.g. `"jpn"`).
    pub iso639_3: &'static str,
    /// Human-readable language name.
    pub name: &'static str,
    /// Representative example text in the language.
    pub example_text: &'static str,
    /// Optional predicate indicating whether a string is worth looking up in this language.
    pub is_text_lookup_worthy: Option<IsTextLookupWorthyFP>,
    /// Optional function to normalize readings (e.g. pinyin tone normalization for Chinese).
    pub reading_normalizer: Option<ReadingNormalizer>,
    /// Pre- and post-processors configured for this language.
    pub text_processors: PreAndPostProcessors,
    /// Optional deinflection transform descriptor for this language.
    pub language_transforms: Option<&'static LanguageTransformDescriptor>,
}

/// This is a mapping of the iso tag to all of the text processors for that language.
/// Any new language should be added to this struct.
#[derive(Debug, Clone)]
pub struct AllLanguageTextProcessors {
    ja: PreAndPostProcessors,
    en: PreAndPostProcessors,
}

/// Pre- and post-processor lists for a language.
#[derive(Debug, Clone, Default)]
pub struct PreAndPostProcessors {
    /// Preprocessors applied before dictionary lookup.
    pub pre: Vec<TextProcessorWithId>,
    /// Postprocessors applied after dictionary lookup.
    pub post: Vec<TextProcessorWithId>,
}

/// Pre- and post-processor lists paired with their identifier strings.
#[derive(Debug, Clone)]
pub struct PreAndPostProcessorsWithId {
    /// Preprocessors with IDs.
    pub pre: Vec<TextProcessorWithId>,
    /// Postprocessors with IDs.
    pub post: Vec<TextProcessorWithId>,
}

/// Language-specific preprocessor bundles.
#[derive(Debug, Clone)]
pub enum PreProcessors {
    /// Japanese preprocessors.
    Ja(Box<JapanesePreProcessors>),
    /// English capitalization preprocessors.
    En(CapitalizationPreProcessors),
}

/// Language-specific postprocessor bundles.
#[derive(Debug, Clone)]
pub enum PostProcessors {
    /// No postprocessors configured.
    None,
}

/// Preprocessor bundles with explicit IDs.
#[derive(Debug, Clone)]
pub enum PreProcessorsWithId {
    /// No preprocessors configured.
    None,
}

/// Postprocessor bundles with explicit IDs.
#[derive(Debug, Clone)]
pub enum PostProcessorsWithId {
    /// No postprocessors configured.
    None,
}

//type TextProcessorDescriptor<T, F> = HashMap<String, TextProcessor<T, F>>;

/// Preprocessors for toggling capitalization on Latin-script text.
#[derive(Debug, Clone)]
pub struct CapitalizationPreProcessors {
    /// Lowercase all characters (`<bool, bool>`).
    pub decapitalize: TextProcessor,
    /// Capitalize the first character (`<bool, bool>`).
    pub capitalize_first_letter: TextProcessor,
}

#[derive(Debug, Clone)]
struct AlphabeticDiacriticsProcessor {
    /// <bool, F>
    pub remove_alphabetic_diacritics: TextProcessor,
}

/// Bundle of Japanese-specific text preprocessors.
#[derive(Debug, Clone)]
pub struct JapanesePreProcessors {
    /// Convert halfwidth katakana to fullwidth (`<bool, bool>`).
    pub convert_half_width_characters: TextProcessor,
    /// Convert romaji to hiragana (`<bool, bool>`).
    pub alphabetic_to_hiragana: TextProcessor,
    /// Normalize combining dakuten/handakuten marks (`<bool, bool>`).
    pub normalize_combining_characters: TextProcessor,
    /// Convert between fullwidth and normal ASCII alphanumerics.
    pub alphanumeric_width_variants: BidirectionalConversionPreProcessor,
    /// Convert between hiragana and katakana.
    pub convert_hiragana_to_katakana: BidirectionalConversionPreProcessor,
    /// Collapse emphatic character repetitions (`<[bool; 2], [bool; 2]>`).
    pub collapse_emphatic_sequences: TextProcessor,
}

// #[derive(Debug, Clone)]
// pub struct CapitalizationPreProcessors {
//     pub decapitalize: TextProcessor<bool, bool>,
// }

/// Global registry mapping ISO language codes to their [`LanguageDescriptor`].
pub static LANGUAGE_DESCRIPTOR_MAP: LazyLock<IndexMap<&str, LanguageDescriptor>> =
    LazyLock::new(|| {
        IndexMap::from([
            (
                "ja",
                LanguageDescriptor {
                    iso: "ja",
                    iso639_3: "jpn",
                    name: "Japanese",
                    example_text: "読め",
                    is_text_lookup_worthy: Some(is_string_partially_japanese),
                    reading_normalizer: None,
                    text_processors: PreAndPostProcessors {
                        pre: vec![
                            TextProcessorWithId {
                                id: "convert_half_width_characters",
                                processor: CONVERT_HALF_WIDTH_CHARACTERS,
                            },
                            TextProcessorWithId {
                                id: "alphabetic_to_hiragana",
                                processor: ALPHABETIC_TO_HIRAGANA,
                            },
                            TextProcessorWithId {
                                id: "normalize_combining_characters",
                                processor: NORMALIZE_COMBINING_CHARACTERS,
                            },
                            TextProcessorWithId {
                                id: "normalize_cjk_compatibility_characters",
                                processor: NORMALIZE_CJK_COMPATIBILITY_CHARACTERS,
                            },
                            TextProcessorWithId {
                                id: "normalize_radical_characters",
                                processor: NORMALIZE_RADICAL_CHARACTERS,
                            },
                            TextProcessorWithId {
                                id: "standardize_kanji",
                                processor: STANDARDIZE_KANJI,
                            },
                            TextProcessorWithId {
                                id: "alphanumeric_width_variants",
                                processor: ALPHANUMERIC_WIDTH_VARIANTS,
                            },
                            TextProcessorWithId {
                                id: "convert_hiragana_to_katakana",
                                processor: CONVERT_HIRAGANA_TO_KATAKANA,
                            },
                            TextProcessorWithId {
                                id: "collapse_emphatic_sequences",
                                processor: COLLAPSE_EMPHATIC_SEQUENCES,
                            },
                        ],
                        post: vec![],
                    },
                    language_transforms: Some(&*JAPANESE_TRANSFORMS_DESCRIPTOR),
                },
            ),
            (
                "en",
                LanguageDescriptor {
                    iso: "en",
                    iso639_3: "eng",
                    name: "English",
                    example_text: "read",
                    is_text_lookup_worthy: None,
                    reading_normalizer: None,
                    text_processors: PreAndPostProcessors {
                        pre: vec![
                            TextProcessorWithId {
                                id: "decapitalize",
                                processor: DECAPITALIZE,
                            },
                            TextProcessorWithId {
                                id: "capitalize_first_letter",
                                processor: CAPITALIZE_FIRST_LETTER,
                            },
                        ],
                        post: vec![],
                    },
                    language_transforms: Some(&*ENGLISH_TRANSFORMS_DESCRIPTOR),
                },
            ),
            (
                "de",
                LanguageDescriptor {
                    iso: "de",
                    iso639_3: "deu",
                    name: "German",
                    example_text: "gelesen",
                    is_text_lookup_worthy: None,
                    reading_normalizer: None,
                    text_processors: PreAndPostProcessors {
                        pre: vec![
                            TextProcessorWithId {
                                id: "decapitalize",
                                processor: DECAPITALIZE,
                            },
                            TextProcessorWithId {
                                id: "capitalize_first_letter",
                                processor: CAPITALIZE_FIRST_LETTER,
                            },
                            TextProcessorWithId {
                                id: "eszett",
                                processor: ESZETT_PREPROCESSOR,
                            },
                        ],
                        post: vec![],
                    },
                    language_transforms: Some(&*GERMAN_TRANSFORMS_DESCRIPTOR),
                },
            ),
            (
                "es",
                LanguageDescriptor {
                    iso: "es",
                    iso639_3: "spa",
                    name: "Spanish",
                    example_text: "leer",
                    is_text_lookup_worthy: None,
                    reading_normalizer: None,
                    text_processors: PreAndPostProcessors {
                        pre: vec![
                            TextProcessorWithId {
                                id: "decapitalize",
                                processor: DECAPITALIZE,
                            },
                            TextProcessorWithId {
                                id: "capitalize_first_letter",
                                processor: CAPITALIZE_FIRST_LETTER,
                            },
                        ],
                        post: vec![],
                    },
                    language_transforms: Some(&*SPANISH_TRANSFORMS_DESCRIPTOR),
                },
            ),
            (
                "yue",
                LanguageDescriptor {
                    iso: "yue",
                    iso639_3: "yue",
                    name: "Cantonese",
                    example_text: "讀",
                    is_text_lookup_worthy: None,
                    reading_normalizer: None,
                    text_processors: PreAndPostProcessors {
                        pre: vec![TextProcessorWithId {
                            id: "normalize_radical_characters",
                            processor: NORMALIZE_RADICAL_CHARACTERS,
                        }],
                        post: vec![],
                    },
                    language_transforms: None,
                },
            ),
            (
                "zh",
                LanguageDescriptor {
                    iso: "zh",
                    iso639_3: "zho",
                    name: "Chinese",
                    example_text: "读",
                    is_text_lookup_worthy: Some(crate::zh::chinese::is_string_partially_chinese),
                    reading_normalizer: Some(crate::zh::chinese::normalize_pinyin),
                    text_processors: PreAndPostProcessors {
                        pre: vec![TextProcessorWithId {
                            id: "normalize_radical_characters",
                            processor: NORMALIZE_RADICAL_CHARACTERS,
                        }],
                        post: vec![],
                    },
                    language_transforms: None,
                },
            ),
        ])
    });
