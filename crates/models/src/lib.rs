//! Pure `serde` output data models and UTF-8 hover-slice helpers for `yomichan_rs`.
//!
//! This crate intentionally has **zero** SQLite, HTTP, archive, or GUI dependencies so
//! IPC layers, extensions, and lightweight clients can share exact dictionary types.

pub mod anki;
pub mod dictionary;
pub mod freq;
pub mod text;

pub use anki::AnkiNoteMatch;
pub use dictionary::{
    DictionaryEntryType, DictionaryInflectionRuleChainCandidate,
    EntryInflectionRuleChainCandidatesKey, KanjiDictionaryEntry, KanjiFrequency, KanjiStat,
    KanjiStatGroups, LinkedDefinition, NumOrStr, TermDefinition, TermDictionaryEntry,
    TermFrequency, TermHeadword, TermPronunciation, TermSource, TextProcessorRuleChainCandidate,
};
pub use freq::{normalize_frequency_rank, FrequencyInfo};
pub use text::{
    slice_from_byte_offset, snap_byte_offset_to_word_start, DEFAULT_MAX_HOVER_SCAN_CHARS,
};
pub use yomichanrs_importer::dictionary_database::TermSourceMatchSource;
