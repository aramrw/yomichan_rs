//! # Backend Engine
//!
//! The backend handles the coordination between the database, the text scanner,
//! and user profiles. It provides the internal logic used by the [`Yomichan`](crate::Yomichan)
//! facade.
//!
//! Most users should interact with [`Yomichan`](crate::Yomichan) directly rather than
//! using the backend.

use std::sync::Arc;

use crate::translator::types::FindTermsMatchType;
use crate::{
    database::{DictionaryDatabaseError, DictionaryService, DictionarySummary},
    scanner::core::TextScanner,
    settings::core::YomichanOptions,
    settings::environment::EnvironmentInfo,
    utils::errors::YomichanError,
    Ptr, Yomichan,
};
//use native_model::decode;

#[cfg(feature = "anki")]
use crate::anki::core::DisplayAnki;

pub struct Backend {
    pub _environment: EnvironmentInfo,
    #[cfg(feature = "anki")]
    pub anki: Ptr<DisplayAnki>,
    pub scanner: TextScanner,
    pub db: Arc<dyn DictionaryService>,
    pub options: Ptr<YomichanOptions>,
}

impl Backend {
    pub fn new(db: Arc<dyn DictionaryService>) -> Result<Self, Box<DictionaryDatabaseError>> {
        let opts_blob = db.get_settings()?;
        let options = match opts_blob {
            Some(blob) => YomichanOptions::decode_settings_blob(&blob).map_err(|e| {
                Box::new(DictionaryDatabaseError::Database(Box::new(
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Blob,
                        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
                    ),
                )))
            })?,
            None => YomichanOptions::new(),
        };
        let options = Ptr::new(options);
        #[cfg(feature = "anki")]
        let anki = Ptr::new(DisplayAnki::default_latest_with_db(
            options.clone(),
            db.clone(),
        ));
        let backend = Self {
            _environment: EnvironmentInfo::default(),
            scanner: TextScanner::new(db.clone()),
            #[cfg(feature = "anki")]
            anki,
            db,
            options,
        };
        Ok(backend)
    }

    /// The internal impl to write global options to the database.
    pub(crate) fn _update_settings_internal(&self) -> Result<(), Box<DictionaryDatabaseError>> {
        let opts = self.options.read();
        let blob = opts.encode_json().map_err(|e| {
            tracing::error!("Failed to serialize YomichanOptions as JSON: {:?}", e);
            DictionaryDatabaseError::Database(Box::new(rusqlite::Error::ToSqlConversionFailure(
                Box::new(e),
            )))
        })?;
        self.db.set_settings(&blob)?;
        Ok(())
    }
}

impl Yomichan {
    /// Saves global options for all profiles to the database;
    /// meant to be called after mutating a profile (e.g. via [`Self::with_profile_mut`]).
    pub fn save_settings(&self) -> Result<(), YomichanError> {
        self.backend._update_settings_internal()?;
        Ok(())
    }

    #[cfg(feature = "anki")]
    /// Returns a direct handle to the Anki integration for the current profile.
    pub fn anki(&self) -> crate::utils::PtrRGuard<DisplayAnki> {
        self.backend.anki.read_arc()
    }

    /// Sets the current profile's main language.
    ///
    /// Only updates the language in memory; call [`Self::save_settings`] to persist.
    pub fn set_language(&self, language_iso: &str) -> Result<(), YomichanError> {
        self.with_profile_mut(|profile| {
            profile.set_language(language_iso);
        })
    }

    /// Enables or disables part-of-speech filtering across all dictionaries in the active profile.
    pub fn set_parts_of_speech_filter(&self, enabled: bool) -> Result<(), YomichanError> {
        self.with_profile_mut(|profile| {
            for dict in profile.dictionaries_mut().values_mut() {
                dict.parts_of_speech_filter = enabled;
            }
        })
    }

    /// Reorders the active profile's dictionaries in memory so lookup priority matches `ordered_names`.
    /// Call [`Self::save_settings`] afterwards to persist the new order to the database.
    pub fn reorder_dictionaries(&self, ordered_names: &[String]) -> Result<(), YomichanError> {
        self.with_profile_mut(|profile| {
            profile.reorder_dictionaries(ordered_names);
        })
    }

    /// Sets the text scanning search resolution (`Word` for spaced languages, `Letter` for CJK).
    pub fn set_search_resolution(
        &self,
        resolution: crate::settings::core::SearchResolution,
    ) -> Result<(), YomichanError> {
        self.with_profile_mut(|profile| {
            profile.options_mut().translation.search_resolution = resolution;
        })
    }

    /// Sets the preferred frequency dictionary used to sort term search results.
    pub fn set_sort_frequency_dictionary(&self, dict: Option<String>) -> Result<(), YomichanError> {
        self.with_profile_mut(|profile| {
            profile.options_mut().general.sort_frequency_dictionary = dict;
        })
    }

    /// Sets the sort order (`Ascending` = rank-based, `Descending` = occurrence-based)
    /// used when sorting term search results by a frequency dictionary.
    pub fn set_sort_frequency_dictionary_order(
        &self,
        order: crate::translator::types::FindTermsSortOrder,
    ) -> Result<(), YomichanError> {
        self.with_profile_mut(|profile| {
            profile.options_mut().general.sort_frequency_dictionary_order = order;
        })
    }

    pub fn dictionary_summaries(&self) -> Result<Vec<DictionarySummary>, YomichanError> {
        Ok(self.db.get_dictionary_summaries()?)
    }

    /// Returns a map of dictionary title to raw `styles.css` for all dictionaries with non-empty styles.
    pub fn dictionary_styles(
        &self,
    ) -> Result<std::collections::HashMap<String, String>, YomichanError> {
        let summaries = self.db.get_dictionary_summaries()?;
        Ok(summaries
            .into_iter()
            .filter(|s| !s.styles.trim().is_empty())
            .map(|s| (s.title, s.styles))
            .collect())
    }

    pub fn dictionary_count(&self) -> Result<usize, YomichanError> {
        Ok(self.db.get_dictionary_count()?)
    }

    // 1. Remove from database + all profiles in memory
    // 2. Persist updated options to database
    pub fn remove_dictionary(&self, name: &str) -> Result<(), YomichanError> {
        self.db.remove_dictionary_by_name(name)?;

        let remaining_with_terms: Vec<String> = self
            .db
            .get_dictionary_summaries()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.counts.terms.total > 0)
            .map(|s| s.title)
            .collect();

        {
            let opts_ptr = self.options();
            let opts = opts_ptr.write();
            for profile in opts.profiles.values() {
                profile.with_ptr_mut(|p| {
                    p.dictionaries_mut().swap_remove(name);
                    if p.main_dictionary() == name {
                        let fallback = remaining_with_terms
                            .iter()
                            .find(|title| p.dictionaries().contains_key(title.as_str()))
                            .cloned()
                            .or_else(|| p.dictionaries().keys().next().cloned())
                            .unwrap_or_default();
                        p.set_main_dictionary(fallback);
                    }
                    if p.options().general.sort_frequency_dictionary.as_deref() == Some(name) {
                        p.options_mut().general.sort_frequency_dictionary = None;
                    }
                });
            }
        }

        self.save_settings()?;
        self.backend.scanner.clear_caches();

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FindTermsDetails {
    pub match_type: Option<FindTermsMatchType>,
    pub deinflect: Option<bool>,
    pub primary_reading: Option<String>,
}
impl Default for FindTermsDetails {
    fn default() -> Self {
        Self {
            match_type: Some(FindTermsMatchType::Exact),
            deinflect: Some(true),
            primary_reading: None,
        }
    }
}
