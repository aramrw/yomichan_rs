//! Language-agnostic multi-language deinflector and text-processing library.
//!
//! This crate is a Rust reimplementation of Yomitan's `MultiLanguageTransformer`,
//! providing inflection/conjugation reversal, text preprocessors/postprocessors,
//! reading normalizers, and language descriptors for Japanese, English, Spanish,
//! German, Chinese, and Cantonese.
//!
//! # Quick Start
//!
//! ```rust
//! use deinflector::multi_language_transformer::MultiLanguageTransformer;
//!
//! let mlt = MultiLanguageTransformer::default();
//! let candidates = mlt.transform("de", "aufgemacht");
//! assert!(candidates.iter().any(|c| c.text == "aufmachen"));
//! ```

#![allow(dead_code, unused_imports)]

pub type FastHashMap<K, V> = rapidhash::RapidHashMap<K, V>;
pub type FastHashSet<T> = rapidhash::RapidHashSet<T>;
pub type FastIndexMap<K, V> = indexmap::IndexMap<K, V, rapidhash::fast::RandomState>;

/// CJK Unicode codepoint ranges and helper predicates.
pub mod cjk_utils;
/// German deinflection rules and language module.
pub mod de;
/// Static language descriptors and processor registries for all supported languages.
pub mod descriptors;
/// English deinflection rules and language module.
pub mod en;
/// Spanish deinflection rules and language module.
pub mod es;
/// Japanese deinflection rules and character/reading utilities.
pub mod ja;
/// Core data types for text processors, replacements, and language metadata.
pub mod language_d;
/// High-level query helpers over the supported language descriptors.
pub mod languages;
/// Token-to-headword matching helpers (shared by `deinflector` and `yomichanrs-cli`).
pub mod matcher;
/// Multi-language deinflection engine ([`multi_language_transformer::MultiLanguageTransformer`]).
pub mod multi_language_transformer;
/// Reusable text preprocessors (width conversion, kana conversion, etc.).
pub mod text_preprocessors;
/// Reusable text processors (capitalization, diacritic removal, radical normalization).
pub mod text_processors;
/// Core `LanguageTransformer` engine, rule types, conditions, and trace structures.
pub mod transformer;
/// Helper constructors for building inflection and stem-change rules.
pub mod transforms;
/// Thin wrappers around `wana_kana` for romaji/kana conversion.
pub mod wanakana;
/// Chinese text utilities and language module.
pub mod zh;
