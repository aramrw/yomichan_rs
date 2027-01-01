//! High-level query functions for supported languages, their text processors,
//! reading normalizers, and transform descriptors.

use std::sync::Arc;

use crate::{
    descriptors::{PostProcessors, PreProcessors},
    language_d::{AnyTextProcessor, TextProcessorWithId},
};

use super::{
    descriptors::{self, LANGUAGE_DESCRIPTOR_MAP},
    language_d::{
        LanguageAndProcessors, LanguageAndReadingNormalizer, LanguageAndTransforms, LanguageSummary,
    },
};

/// Returns summary metadata for every language registered in [`LANGUAGE_DESCRIPTOR_MAP`].
pub fn get_language_summaries() -> Vec<LanguageSummary> {
    LANGUAGE_DESCRIPTOR_MAP
        .values()
        .map(|entry| LanguageSummary {
            name: entry.name,
            iso: entry.iso,
            iso639_3: entry.iso639_3,
            example_text: entry.example_text,
        })
        .collect::<Vec<LanguageSummary>>()
}

#[test]
fn test_get_language_summaries() {
    let summaries = get_language_summaries();
    let isos: Vec<&str> = summaries.iter().map(|s| s.iso).collect();
    assert!(isos.contains(&"ja"));
    assert!(isos.contains(&"de"));
    assert!(isos.contains(&"en"));
    assert!(isos.contains(&"es"));
    assert!(isos.contains(&"yue"));
    assert!(isos.contains(&"zh"));

    assert!(is_text_lookup_worthy("日本語", "ja"));
    assert!(!is_text_lookup_worthy("hello", "ja"));
    assert!(is_text_lookup_worthy("中文", "zh"));
    assert!(!is_text_lookup_worthy("hello", "zh"));
    assert!(is_text_lookup_worthy("hallo", "de"));
    assert!(is_text_lookup_worthy("hello", "en"));
    assert!(is_text_lookup_worthy("hola", "es"));
    assert!(is_text_lookup_worthy("廣東話", "yue"));
    assert!(!is_text_lookup_worthy("hello", "unknown_lang"));
}

/// Returns all languages that define a custom reading normalizer function.
pub fn get_all_language_reading_normalizers() -> Vec<LanguageAndReadingNormalizer> {
    LANGUAGE_DESCRIPTOR_MAP
        .values()
        .filter_map(|entry| {
            if let Some(reading_normalizer) = entry.reading_normalizer {
                return Some(LanguageAndReadingNormalizer {
                    iso: entry.iso,
                    reading_normalizer,
                });
            };
            None
        })
        .collect::<Vec<LanguageAndReadingNormalizer>>()
}

/// Returns `true` if `text` is worth looking up for `language` (e.g. contains Japanese characters for `"ja"`).
///
/// Returns `false` if `language` is unknown, and `true` if the language has no custom predicate.
pub fn is_text_lookup_worthy(text: &str, language: &str) -> bool {
    if let Some(descriptor) = LANGUAGE_DESCRIPTOR_MAP.get(language) {
        return descriptor.is_text_lookup_worthy.map_or(true, |itlw_fn| itlw_fn(text));
        // if let Some(itlw_fn) = descriptor.is_text_lookup_worthy {
        //     return itlw_fn(text);
        // }
    }
    false
}

/// Returns the [`LanguageAndTransforms`] descriptors for all languages that support deinflection.
pub fn get_all_language_transform_descriptors() -> Vec<LanguageAndTransforms> {
    let mut results: Vec<LanguageAndTransforms> = Vec::new();
    for entry in LANGUAGE_DESCRIPTOR_MAP.values() {
        if let Some(language_transforms) = entry.language_transforms {
            let item = LanguageAndTransforms {
                iso: entry.iso,
                language_transforms: language_transforms.clone(),
            };
            results.push(item);
        }
    }
    results
}

/// Retrieves a list of language processors for all configured languages.
///
/// This function iterates over the `LANGUAGE_DESCRIPTOR_MAP`, and for each language,
/// it extracts the ISO code, and clones its pre-defined text preprocessors and postprocessors.
/// The structure of `LanguageDescriptor` in Rust already stores processors in a format
/// (`Vec<TextProcessorWithId>`) that matches the desired output, simplifying the translation
/// from the JavaScript equivalent which performs an object-to-array transformation.
///
/// # Returns
///
/// A `Vec<LanguageAndProcessors>` where each element contains the ISO code
/// and the respective lists of preprocessors and postprocessors.
pub fn get_all_language_text_processors() -> Vec<LanguageAndProcessors> {
    let mut processor_results = Vec::with_capacity(LANGUAGE_DESCRIPTOR_MAP.values().len());

    for lang_descriptor in LANGUAGE_DESCRIPTOR_MAP.values() {
        let iso = lang_descriptor.iso;
        let pre: Vec<TextProcessorWithId> = lang_descriptor.text_processors.pre.clone();
        let post: Vec<TextProcessorWithId> = lang_descriptor.text_processors.post.clone();
        processor_results.push(LanguageAndProcessors { iso, pre, post });
    }
    processor_results
}
