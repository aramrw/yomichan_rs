//! # Data Models
//!
//! This module re-exports the pure `serde` output data models from [`yomichanrs_models`].
//!
//! ## Main Models
//!
//! - **[`TermDictionaryEntry`](crate::models::dictionary::TermDictionaryEntry)**: Represents a single matched term from a dictionary.
//! - **[`TermDefinition`](crate::models::dictionary::TermDefinition)**: A specific meaning or definition for a term.
//! - **[`TermFrequency`](crate::models::dictionary::TermFrequency)**: Frequency data for a term (e.g., "common" or ranking).

pub use yomichanrs_models::{anki, dictionary, freq, text};
