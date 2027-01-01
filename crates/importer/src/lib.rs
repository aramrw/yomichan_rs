//! # yomichanrs_importer
//!
//! Fast pure-Rust Yomichan/Yomitan dictionary archive deserializer (`.zip` or extracted folder).
//!
//! ## Cargo features
//! - `rayon`: Parallel bank parsing across CPU cores
//! - `simd`: `simd-json` parsing
//! - `full`: Enables `rayon` and `simd`
//! - `trace`: Enables `tracing` debug logs
//!
//! ```toml
//! [dependencies]
//! yomichanrs_importer = { version = "0.0.3", features = ["full"] }
//! ```
//!
//! ## Load into memory
//!
//! ```no_run
//! use yomichanrs_importer::import_dictionary;
//!
//! let data = import_dictionary("path/to/dictionary.zip").unwrap();
//! println!("{} ({} terms)", data.summary.title, data.term_list.len());
//! ```
//!
//! ## Stream batches
//!
//! Used by [`yomichan_rs`](https://github.com/aramrw/yomichan_rs) to parse archives on a
//! producer thread and write each [`ImportBatch`] to SQLite over a bounded channel.
//!
//! ```no_run
//! use yomichanrs_importer::{ImportBatch, import_dictionary_streaming};
//!
//! let summary = import_dictionary_streaming("path/to/dictionary.zip", |batch| {
//!     match batch {
//!         ImportBatch::Terms(_terms) => {}
//!         ImportBatch::TermMeta(_meta) => {}
//!         ImportBatch::Kanji(_kanji) => {}
//!         ImportBatch::KanjiMeta(_meta) => {}
//!         ImportBatch::Tags(_tags) => {}
//!     }
//!     Ok(())
//! }).unwrap();
//! ```
//!
//! ## Modules
//!
//! - [`dictionary_data`]: Raw Yomichan/Yomitan JSON schema types
//! - [`dictionary_database`]: Normalized database row structs and [`DatabaseDictionaryData`]
//! - [`dictionary_importer`]: [`import_dictionary`], [`import_dictionary_streaming`], [`ImportBatch`], and [`dictionary_importer::DictionarySummary`]
//! - [`structured_content`]: Zero-AST HTML renderer and [`structured_content::strip_html_to_plain_text`]
//! - [`errors`]: [`errors::ImportError`] and archive/schema error variants
//! - [`utils`]: Shared helper utilities

pub mod dictionary_data;
pub mod dictionary_database;
pub mod dictionary_importer;
pub mod errors;
#[cfg(test)]
mod test;
// pub mod ptr;
pub mod structured_content;
// pub mod test_utils;
pub mod utils;

pub use dictionary_database::DatabaseDictionaryData;
pub use dictionary_importer::{ImportBatch, import_dictionary, import_dictionary_streaming};

#[cfg(test)]
mod importer_tests {
    use crate::{
        dictionary_database::DatabaseDictionaryData, dictionary_importer::import_dictionary,
    };
    use tracing_subscriber;

    #[test]
    fn dict() {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .try_init();

        let path = std::path::Path::new("./dictionaries/wty-es-en");
        let _: DatabaseDictionaryData = import_dictionary(path).unwrap();
    }

    #[ignore]
    #[test]
    fn dict_write_data() {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .try_init();

        let path = std::path::Path::new("./dictionaries/wty-es-en");
        let data: DatabaseDictionaryData = import_dictionary(path).unwrap();
        let data_pretty = serde_json::to_string_pretty(&data).unwrap();
        std::fs::write("./data.json", data_pretty).unwrap();
    }

    #[ignore]
    #[test]
    fn with_pprof() {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let guard = pprof::ProfilerGuardBuilder::default()
            .frequency(1000)
            .blocklist(&["libc", "libgcc", "pthread", "vdso"])
            .build()
            .unwrap();

        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .try_init();
        let path = std::path::Path::new("./dictionaries/wty-es-es");
        let _: DatabaseDictionaryData = import_dictionary(path).unwrap();

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Ok(report) = guard.report().build() {
            let file = std::fs::File::create("flamegraph.svg").unwrap();
            report.flamegraph(file).unwrap();
        };
    }
}
