//! # Yomichan RS
//!
//! A high-performance Rust engine for processing and searching Yomitan-format dictionaries.
//!
//! `yomichan_rs` provides a unified, thread-safe API for dictionary lookups, text scanning,
//! and Anki integration. It is designed to be embedded in applications that need
//! fast and accurate Japanese (and other language) dictionary features.
//!
//! ## Quick Start
//!
//! To use the engine, follow these steps in order:
//!
//! ### 1. Initialize
//! The main entry point is the [`Yomichan`] struct. Initializing it requires a path to a
//! database file (`.ycd`).
//!
//! ```rust,no_run
//! use yomichan_rs::Yomichan;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let ycd = Yomichan::new("path/to/database.ycd")?;
//! # Ok(())
//! # }
//! ```
//!
//! ### 2. Import Dictionaries
//! You must import Yomitan-format dictionaries (usually `.zip` files) before you can search.
//! This automatically updates the persistent settings in the database.
//!
//! ```rust,no_run
//! # use yomichan_rs::Yomichan;
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let ycd = Yomichan::new("db.ycd")?;
//! let dictionary_paths = vec!["path/to/jmdict.zip", "path/to/kanjidic.zip"];
//!
//! // Import multiple dictionaries at once
//! ycd.import_dictionaries(&dictionary_paths)?;
//! # Ok(())
//! # }
//! ```
//!
//! ### 3. Configure
//! You can change settings like the active language or enable/disable specific dictionaries.
//! Remember to call [`Yomichan::save_settings`] to persist these changes.
//!
//! ```rust,no_run
//! # use yomichan_rs::Yomichan;
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let ycd = Yomichan::new("db.ycd")?;
//! // Set the primary language to Spanish
//! ycd.set_language("es")?;
//!
//! // Persist changes to the database
//! ycd.save_settings()?;
//! # Ok(())
//! # }
//! ```
//!
//! ### 4. Search
//! Perform lookups on text. The search result hierarchy is designed for building rich UIs:
//! - **[`SearchSegment`]**: A discrete chunk of the input sentence (a "word").
//! - **[`TermDictionaryEntry`]**: A collection of related meanings (definitions) and written forms (headwords) for a word.
//!
//! To make rendering easy, use the **[`linked_definitions`](TermDictionaryEntry::linked_definitions)** helper.
//!
//! ```rust,no_run
//! # use yomichan_rs::Yomichan;
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let ycd = Yomichan::new("db.ycd")?;
//! let result = ycd.search("日本語が好きです")?;
//!
//! for segment in result.segments {
//!     for entry in &segment.entries {
//!         // Ergonomic helper: automatically links meanings to their headwords
//!         for linked in entry.linked_definitions() {
//!             println!("Meaning from {}:", linked.definition.dictionary);
//!             
//!             for headword in linked.headwords {
//!                 println!("  Variant: {} ({})", headword.term, headword.reading);
//!             }
//!         }
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! ## Feature Flags
//!
//! - `anki`: Enables high-level Anki integration via AnkiConnect.
//! - `audio`: (Optional) Features for audio playback and management.

/// Anki integration and note generation.
#[cfg(feature = "anki")]
pub mod anki;
/// Term audio resolution and downloading.
#[cfg(feature = "audio")]
pub mod audio;
mod backend;
/// Database interaction, schema definition, and import logic.
pub mod database;
/// Data models representing dictionaries, terms, definitions, and frequencies.
pub mod models;
/// Text scanning and sentence parsing algorithms.
pub mod scanner;
/// Settings, profiles, and application configuration.
pub mod settings;
/// Core translation logic to interpret dictionary database entries.
pub mod translator;
/// Utility types, custom errors, and test helpers.
pub mod utils;

pub type FastHashMap<K, V> = rapidhash::RapidHashMap<K, V>;
pub type FastHashSet<T> = rapidhash::RapidHashSet<T>;
pub type FastIndexMap<K, V> = indexmap::IndexMap<K, V, rapidhash::fast::RandomState>;
pub type FastIndexSet<T> = indexmap::IndexSet<T, rapidhash::fast::RandomState>;

use backend::Backend;
use database::dictionary_database::DictionaryDatabase;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// public re-exports:
pub use crate::database::dictionary_importer;
pub use crate::database::DictionaryService;
pub use crate::models::dictionary::{
    TermDefinition, TermDictionaryEntry, TermFrequency, TermHeadword, TermPronunciation,
};
pub use crate::models::freq::{normalize_frequency_rank, FrequencyInfo};
pub use crate::scanner::core::{
    slice_from_byte_offset, snap_byte_offset_to_word_start, OffsetSearchResult, SearchResult,
    SearchSegment, TermSearchResults, TermSearchResultsSegment, TextScanner,
    DEFAULT_MAX_HOVER_SCAN_CHARS,
};
#[cfg(feature = "anki")]
use crate::settings::core::AnkiOptions;
pub use crate::settings::core::{ProfileResult, YomichanProfile};
pub use crate::translator::Translator;
pub use crate::utils::errors::{DBError, InitError, YomichanError};
pub use crate::utils::{Ptr, PtrRGuard, PtrWGuard};

// External re-exports
#[cfg(feature = "anki")]
pub use anki_direct;
pub use deinflector;
pub use indexmap;
pub use parking_lot;
pub use yomichanrs_importer as importer;
pub use yomichanrs_models;

/// A Yomichan Dictionary instance, providing a comprehensive interface for dictionary lookups,
/// text processing, and anki integration.
pub struct Yomichan {
    db_path: PathBuf,
    db: Arc<DictionaryDatabase>,
    backend: Backend,
    #[cfg(feature = "audio")]
    audio_client: parking_lot::Mutex<Option<audio::AudioClient>>,
}

impl Yomichan {
    /// Creates a new `Yomichan` instance and initializes the backend database.
    ///
    /// If a directory is provided, it searches for a database file or creates one inside
    /// a `yomichan_rs` subdirectory.
    ///
    /// # Arguments
    /// * `path` - A path to a `.ycd` file or a directory where the database should be stored.
    pub fn new(path: impl AsRef<Path>) -> Result<Self, YomichanError> {
        let path = path.as_ref().to_path_buf();
        let db_path = resolve_db_path(path)?;
        let db = Arc::new(
            DictionaryDatabase::try_new(&db_path)
                .map_err(|err| InitError::DatabaseConnectionFailed(err.to_string()))?,
        );
        let backend = Backend::new(db.clone())?;
        Ok(Self {
            db_path,
            db,
            backend,
            #[cfg(feature = "audio")]
            audio_client: parking_lot::Mutex::new(None),
        })
    }

    /// Returns the resolved path to the underlying `.ycd` database file.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Returns the currently selected profile's ISO language code.
    pub fn language(&self) -> Result<String, YomichanError> {
        self.with_profile(|profile| profile.options().general.language.clone())
    }

    /// Returns normalized and raw frequency metadata for a single `lemma` across all enabled
    /// frequency dictionaries in the current profile.
    pub fn get_frequencies(&self, lemma: &str) -> Result<Vec<FrequencyInfo>, YomichanError> {
        let mut map = self.get_frequencies_bulk(&[lemma.to_string()])?;
        Ok(map.remove(lemma).unwrap_or_default())
    }

    /// Batch-fetches normalized and raw frequency metadata for multiple `lemmas` in one SQLite pass.
    pub fn get_frequencies_bulk(
        &self,
        lemmas: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<FrequencyInfo>>, YomichanError> {
        use crate::database::dictionary_database::DatabaseMetaMatchType;
        use indexmap::IndexSet;
        use yomichanrs_importer::dictionary_data::TermMetaFreqDataMatchType;

        if lemmas.is_empty() {
            return Ok(std::collections::HashMap::new());
        }

        let enabled_dicts: IndexSet<String> = self.with_profile(|p| {
            p.dictionaries()
                .iter()
                .filter(|(_, d)| d.enabled)
                .map(|(k, _)| k.clone())
                .collect()
        })?;

        let stats = self.db.frequency_dictionary_stats()?;

        let keys: IndexSet<String> = lemmas.iter().cloned().collect();
        let metas = self.db.find_term_meta_bulk(&keys, &enabled_dicts)?;

        let mut best_by_term_dict: std::collections::HashMap<(String, String), (u32, Option<String>)> =
            std::collections::HashMap::new();

        for meta in metas {
            if let DatabaseMetaMatchType::Frequency(freq) = meta.data {
                let info = match &freq.data {
                    TermMetaFreqDataMatchType::WithReading(wr) => wr.frequency.get_frequency_info(),
                    TermMetaFreqDataMatchType::Generic(g) => g.get_frequency_info(),
                };
                if info.frequency <= 0 {
                    continue;
                }
                let rank = info.frequency.min(u32::MAX as i128) as u32;
                let key = (meta.term.clone(), meta.dictionary.clone());
                best_by_term_dict
                    .entry(key)
                    .and_modify(|existing| {
                        if rank < existing.0 {
                            *existing = (rank, info.display_value.clone());
                        }
                    })
                    .or_insert((rank, info.display_value));
            }
        }

        let mut result: std::collections::HashMap<String, Vec<FrequencyInfo>> =
            std::collections::HashMap::new();
        for ((term, dictionary), (rank, display_value)) in best_by_term_dict {
            let max_rank = stats.get(&dictionary).copied().unwrap_or(rank.max(2));
            let normalized = normalize_frequency_rank(rank, max_rank);
            result.entry(term).or_default().push(FrequencyInfo {
                dictionary,
                rank,
                display_value,
                normalized,
            });
        }

        for list in result.values_mut() {
            list.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.dictionary.cmp(&b.dictionary)));
        }
        Ok(result)
    }

    /// Returns a reference to the underlying dictionary database.
    pub fn db(&self) -> &Arc<DictionaryDatabase> {
        &self.db
    }

    /// Searches for terms in the given text using the currently selected profile.
    ///
    /// The input text is scanned for matching dictionary terms using a longest-match strategy
    /// and segmented into chunks of matched terms and unmatched raw text, making it suitable
    /// for UI display (e.g., clickable words).
    ///
    /// # Arguments
    /// * `text` - The text to search. Typically a single sentence or word.
    ///
    /// # Returns
    /// A [`SearchResult`] containing parsed segments and matched dictionary entries.
    pub fn search(&self, text: &str) -> Result<SearchResult, YomichanError> {
        tracing::info!("Search requested for text: '{}'", text);
        let profile = self.backend.get_current_profile().map_err(|e| {
            tracing::error!("Failed to get current profile: {:?}", e);
            e
        })?;
        let profile = profile.read();
        let opts = profile.options();
        let res = self
            .backend
            .scanner
            .search_sentence(text, opts)
            .ok_or_else(|| {
                tracing::warn!("search_sentence returned None for text: '{}'", text);
                YomichanError::Search(crate::utils::errors::SearchError::Failed)
            })?;

        tracing::info!("Search found {} total dictionary entries", res.dictionary_entries.len());
        let segments = crate::scanner::core::SentenceParser::parse_to_structured(res);
        tracing::info!("Parsed into {} segments", segments.len());

        Ok(SearchResult {
            segments,
            original_text: text.to_string(),
        })
    }

    /// Searches only at offset 0 of `text`, returning the longest matching segment.
    ///
    /// Ideal for low-latency hover lookups where full-sentence segmentation is unnecessary.
    pub fn search_first(&self, text: &str) -> Result<Option<SearchSegment>, YomichanError> {
        let profile = self.backend.get_current_profile()?;
        let profile = profile.read();
        let opts = profile.options();
        let res = self.backend.scanner.search_at_start(text, opts);
        Ok(res.and_then(crate::scanner::core::SentenceParser::parse_first_segment))
    }

    /// Looks up the longest matching term starting at `byte_offset` inside `text`.
    ///
    /// When the active profile uses [`SearchResolution::Word`](crate::settings::core::SearchResolution::Word),
    /// mid-word hover offsets in non-CJK scripts are snapped back to the beginning of the word.
    /// Returns `Ok(None)` when `byte_offset` is out of bounds or lands on whitespace/control characters.
    pub fn search_at_offset(
        &self,
        text: &str,
        byte_offset: usize,
    ) -> Result<Option<OffsetSearchResult>, YomichanError> {
        let resolution = self.with_profile(|p| p.options().translation.search_resolution)?;
        let effective_offset =
            if resolution == crate::settings::core::SearchResolution::Word {
                snap_byte_offset_to_word_start(text, byte_offset)
            } else {
                byte_offset
            };

        let Some((start_byte, slice)) =
            slice_from_byte_offset(text, effective_offset, DEFAULT_MAX_HOVER_SCAN_CHARS)
        else {
            return Ok(None);
        };

        if slice
            .chars()
            .next()
            .is_none_or(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Ok(None);
        }

        let segment = self.search_first(slice)?;
        Ok(Some(OffsetSearchResult {
            start_byte,
            query: slice.to_string(),
            segment,
        }))
    }

    /// Returns a reusable [`audio::AudioClient`] initialized lazily on first use.
    #[cfg(feature = "audio")]
    pub fn audio_client(&self) -> Result<audio::AudioClient, YomichanError> {
        let mut guard = self.audio_client.lock();
        if let Some(client) = guard.as_ref() {
            return Ok(client.clone());
        }
        let client = audio::AudioClient::new()?;
        *guard = Some(client.clone());
        Ok(client)
    }

    /// Resolves candidate term audio entries for `(term, reading)` using the active profile's
    /// language and audio source settings.
    #[cfg(feature = "audio")]
    pub fn resolve_term_audio(
        &self,
        term: &str,
        reading: &str,
    ) -> Result<Vec<audio::SourceResolution>, YomichanError> {
        let client = self.audio_client()?;
        let (language, audio_opts) = self.with_profile(|profile| {
            (
                profile.options().general.language.clone(),
                profile.options().audio.clone(),
            )
        })?;
        Ok(audio::resolve_audio_with_options(
            &client,
            &audio_opts,
            &language,
            term,
            reading,
        ))
    }

    /// Downloads the first valid term audio for `(term, reading)` using the active profile's
    /// language and audio source settings.
    #[cfg(feature = "audio")]
    pub fn download_term_audio(
        &self,
        term: &str,
        reading: &str,
        preferred_audio_index: Option<usize>,
    ) -> Result<audio::DownloadedAudio, YomichanError> {
        let client = self.audio_client()?;
        let (language, audio_opts) = self.with_profile(|profile| {
            (
                profile.options().general.language.clone(),
                profile.options().audio.clone(),
            )
        })?;
        Ok(audio::download_audio_with_options(
            &client,
            &audio_opts,
            &language,
            term,
            reading,
            preferred_audio_index,
        )?)
    }

    /// Deletes all database files and directories associated with Yomichan in the given path.
    pub fn nuke_database(path: impl AsRef<Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(());
        }
        if path.is_file() {
            if path.extension() == Some(std::ffi::OsStr::new("ycd")) {
                std::fs::remove_file(path)?;
            }
            return Ok(());
        }
        if path.is_dir() {
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                let entry_path = entry.path();
                if entry_path.is_file() && entry_path.extension() == Some(std::ffi::OsStr::new("ycd")) {
                    std::fs::remove_file(entry_path)?;
                }
            }
            // Try to remove the default subdirectory if it exists
            let subdir = path.join("yomichan_rs");
            if subdir.is_dir() {
                let _ = std::fs::remove_dir_all(subdir);
            }
        }
        Ok(())
    }
}

fn resolve_db_path(p: PathBuf) -> Result<PathBuf, Box<InitError>> {
    const DB_FILENAME: &str = "db.ycd";
    const DB_SUBDIR: &str = "yomichan_rs";
    if p.extension() == Some(std::ffi::OsStr::new("ycd")) {
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                std::fs::create_dir_all(parent).map_err(|e| Box::new(InitError::Io(e)))?;
            }
        }
        return Ok(p);
    }
    if p.is_file() {
        return Err(InitError::InvalidPath { p }.into());
    }
    if !p.exists() {
        std::fs::create_dir_all(&p).map_err(|e| Box::new(InitError::Io(e)))?;
        return Ok(p.join(DB_FILENAME));
    }
    if p.is_dir() {
        let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(&p)
            .map_err(|e| Box::new(InitError::Io(e)))?
            .filter_map(Result::ok)
            .collect();
        if let Some(entry) = entries.iter().find(|e| {
            e.path().is_file() && e.path().extension() == Some(std::ffi::OsStr::new("ycd"))
        }) {
            return Ok(entry.path());
        }
        let subdir_path = p.join(DB_SUBDIR);
        if subdir_path.is_dir() {
            return Ok(subdir_path.join(DB_FILENAME));
        }
        let db_path = if entries.is_empty() {
            p.join(DB_FILENAME)
        } else {
            // Only create subdirectory if there are other files present
            let _ = std::fs::create_dir(&subdir_path);
            subdir_path.join(DB_FILENAME)
        };
        return Ok(db_path);
    }
    Err(InitError::InvalidPath { p }.into())
}

#[cfg(test)]
mod yomichan_ergonomics_tests {
    use super::*;
    use crate::utils::test_utils::TEST_PATHS;
    #[test]
    fn test_with_profile_mut_ergonomics() {
        let ycd = Yomichan::new(&TEST_PATHS.tests_yomichan_db_path).unwrap();
        let lang = ycd
            .with_profile_mut(|profile| {
                profile.set_language("es");
                profile.options().general.language.clone()
            })
            .expect("Should access profile");
        assert_eq!(lang, "es");
        let read_lang = ycd
            .with_profile(|profile| profile.options().general.language.clone())
            .expect("Should access profile");
        assert_eq!(read_lang, "es");
    }

    #[test]
    fn test_resolve_db_path_variants() {
        let rel = resolve_db_path(PathBuf::from("relative_test.ycd")).unwrap();
        assert_eq!(rel, PathBuf::from("relative_test.ycd"));

        let base = std::env::temp_dir().join(format!("yomichan_resolve_{}", uuid::Uuid::new_v4()));
        let nested_ycd = base.join("nested").join("custom.ycd");
        let resolved_nested = resolve_db_path(nested_ycd.clone()).unwrap();
        assert_eq!(resolved_nested, nested_ycd);
        assert!(base.join("nested").is_dir());

        let new_dir = base.join("fresh_dir");
        let resolved_dir = resolve_db_path(new_dir.clone()).unwrap();
        assert_eq!(resolved_dir, new_dir.join("db.ycd"));
        assert!(new_dir.is_dir());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_remove_dictionary_clears_sqlite_and_profile() {
        let base = std::env::temp_dir().join(format!("yomichan_rm_{}", uuid::Uuid::new_v4()));
        let db_path = base.join("test.ycd");

        {
            let ycd = Yomichan::new(&db_path).unwrap();
            let conn = ycd.db().conn.lock();
            conn.execute(
                "INSERT INTO summaries (title, data) VALUES (?, ?)",
                rusqlite::params!["TestDict", vec![1u8, 2, 3]],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO terms (id, expression, reading, expression_reverse, reading_reverse, sequence, dictionary, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params!["t1", "Haus", "", "suaH", "", 1i64, "TestDict", vec![1u8]],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO term_meta (id, term, mode, dictionary, data) VALUES (?, ?, ?, ?, ?)",
                rusqlite::params!["m1", "Haus", "freq", "TestDict", vec![1u8]],
            )
            .unwrap();
            drop(conn);

            ycd.with_profile_mut(|p| {
                p.set_main_dictionary("TestDict".to_string());
                p.dictionaries_mut().insert(
                    "TestDict".to_string(),
                    crate::settings::core::DictionaryOptions::new("TestDict".to_string()),
                );
            })
            .unwrap();
            ycd.save_settings().unwrap();

            ycd.remove_dictionary("TestDict").unwrap();

            let conn = ycd.db().conn.lock();
            let summary_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM summaries WHERE title = 'TestDict'", [], |r| r.get(0))
                .unwrap();
            let term_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM terms WHERE dictionary = 'TestDict'", [], |r| r.get(0))
                .unwrap();
            let meta_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM term_meta WHERE dictionary = 'TestDict'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(summary_count, 0);
            assert_eq!(term_count, 0);
            assert_eq!(meta_count, 0);
        }

        let reopened = Yomichan::new(&db_path).unwrap();
        reopened
            .with_profile(|p| {
                assert!(p.main_dictionary().is_empty());
                assert!(!p.dictionaries().contains_key("TestDict"));
            })
            .unwrap();

        let _ = std::fs::remove_dir_all(&base);
    }
}
