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
    settings::core::{ProfileResult, YomichanOptions},
    settings::environment::EnvironmentInfo,
    utils::errors::DBError,
    Ptr, Yomichan,
};
//use native_model::decode;

#[cfg(feature = "anki")]
use crate::anki::core::{DisplayAnki, DisplayAnkiError};

pub struct Backend {
    pub _environment: EnvironmentInfo,
    #[cfg(feature = "anki")]
    pub anki: Ptr<DisplayAnki>,
    pub scanner: TextScanner,
    pub db: Arc<dyn DictionaryService>,
    pub options: Ptr<YomichanOptions>,
}

impl Backend {
    #[cfg(not(feature = "anki"))]
    pub fn new(db: Arc<dyn DictionaryService>) -> Result<Self, Box<DictionaryDatabaseError>> {
        let opts_blob = db.get_settings()?;
        let options = match opts_blob {
            Some(blob) => native_model::decode::<YomichanOptions>(blob)
                .map(|(t, _)| t)
                .map_err(|e| {
                    Box::new(DictionaryDatabaseError::Database(Box::new(
                        rusqlite::Error::FromSqlConversionFailure(
                            0,
                            rusqlite::types::Type::Blob,
                            Box::new(e),
                        ),
                    )))
                })?,
            None => YomichanOptions::new(),
        };
        let backend = Self {
            _environment: EnvironmentInfo::default(),
            scanner: TextScanner::new(db.clone()),
            db: db.clone(),
            options: Ptr::new(options),
        };
        Ok(backend)
    }

    #[cfg(feature = "anki")]
    pub fn default_sync(db: Arc<dyn DictionaryService>) -> Result<Self, DisplayAnkiError> {
        let opts_blob = db
            .get_settings()
            .map_err(|e| DisplayAnkiError::Custom(e.to_string()))?;
        let options: YomichanOptions = match opts_blob {
            Some(blob) => native_model::decode::<YomichanOptions>(blob)
                .map(|(t, _)| t)
                .map_err(|e| DisplayAnkiError::Database(format!("Failed to decode options: {e}")))?,
            None => YomichanOptions::new(),
        };
        let options: Ptr<YomichanOptions> = options.into();
        let anki = Ptr::new(DisplayAnki::default_latest_with_db(
            options.clone(),
            db.clone(),
        ));
        let backend = Self {
            _environment: EnvironmentInfo::default(),
            scanner: TextScanner::new(db.clone()),
            anki,
            db: db.clone(),
            options: options.clone(),
        };
        Ok(backend)
    }

    /// The internal impl to write global options to the database.
    /// Takes an [Option<RwTransaction>] so rwtx's can be reused if necessary.
    ///
    /// # Returns
    ///
    /// * Option<YomichanOptions>: The previous [YomichanOptions] found in the db.
    ///   [None] should only ever happen after [Yomichan] creates a brand new `ycd.db`.
    fn _update_settings_internal(&self) -> Result<(), Box<DictionaryDatabaseError>> {
        let opts = self.options.read();
        let blob = native_model::encode(&*opts)
            .map_err(|e| {
                tracing::error!("native_model::encode failed: {:?}. IDs might be mismatched or shared references (Ptr) might be causing issues with postcard.", e);
                DictionaryDatabaseError::Database(Box::new(rusqlite::Error::ToSqlConversionFailure(Box::new(e))))
            })?;
        self.db.set_settings(&blob)?;
        Ok(())
    }
}

impl Yomichan {
    /// Saves global options for all profiles to the database;
    /// Meant to be called after you mutate a profile
    /// (ie. via [Self::mod_options_mut().get_current_profile_mut])
    pub fn update_options(&self) -> Result<(), Box<DictionaryDatabaseError>> {
        self.backend._update_settings_internal()?;
        Ok(())
    }

    /// Alias for [Self::update_options]
    pub fn save_settings(&self) -> Result<(), Box<DictionaryDatabaseError>> {
        self.update_options()
    }

    #[cfg(feature = "anki")]
    /// Returns a direct handle to the Anki integration for the current profile.
    pub fn anki(&self) -> crate::utils::PtrRGaurd<DisplayAnki> {
        self.backend.anki.read_arc()
    }

    /// Sets the current profile's main language.
    ///
    /// Only updates the language in memory;
    /// To save the set language to the db, call [Self::update_options] after.
    ///
    /// # Example
    ///
    /// Returns [ProfileError::SelectedOutOfBounds] if the language len is out of bounds.
    ///
    /// ```ignore
    /// fn persist_language() -> Option<()> {
    ///    set_language("es").ok()
    /// }
    ///
    /// ```
    pub fn set_language(&self, language_iso: &str) -> ProfileResult<()> {
        self.with_profile_mut(|profile| {
            profile.set_language(language_iso);
        })
    }

    /// Enables or disables part-of-speech filtering across all dictionaries in the active profile.
    pub fn set_parts_of_speech_filter(&self, enabled: bool) -> ProfileResult<()> {
        self.with_profile_mut(|profile| {
            for dict in profile.dictionaries_mut().values_mut() {
                dict.parts_of_speech_filter = enabled;
            }
        })
    }

    /// Reorders the active profile's dictionaries in memory so lookup priority matches `ordered_names`.
    /// Call [`Self::save_settings`] afterwards to persist the new order to the database.
    pub fn reorder_dictionaries(&self, ordered_names: &[String]) -> ProfileResult<()> {
        self.with_profile_mut(|profile| {
            profile.reorder_dictionaries(ordered_names);
        })
    }

    /// Sets the text scanning search resolution (`Word` for spaced languages, `Letter` for CJK).
    pub fn set_search_resolution(
        &self,
        resolution: crate::settings::core::SearchResolution,
    ) -> ProfileResult<()> {
        self.with_profile_mut(|profile| {
            profile.options_mut().translation.search_resolution = resolution;
        })
    }

    /// Sets the preferred frequency dictionary used to sort term search results.
    pub fn set_sort_frequency_dictionary(&self, dict: Option<String>) -> ProfileResult<()> {
        self.with_profile_mut(|profile| {
            profile.options_mut().general.sort_frequency_dictionary = dict;
        })
    }

    /// Sets the sort order (`Ascending` = rank-based, `Descending` = occurrence-based)
    /// used when sorting term search results by a frequency dictionary.
    pub fn set_sort_frequency_dictionary_order(
        &self,
        order: crate::translator::types::FindTermsSortOrder,
    ) -> ProfileResult<()> {
        self.with_profile_mut(|profile| {
            profile.options_mut().general.sort_frequency_dictionary_order = order;
        })
    }

    /// Deletes dictionaries from the database and options by name, in memory only.
    pub fn delete_dictionaries_by_names_in_memory(
        &self,
        names: &[impl AsRef<str>],
    ) -> Result<(), DBError> {
        let opts = self.options();
        let opts_guard = opts.read();
        let current_profile_ptr = opts_guard
            .get_current_profile()
            .map_err(|e| DBError::from(e))?;
        current_profile_ptr.with_ptr_mut(|prof| {
            let dictionaries = prof.dictionaries_mut();
            for name in names {
                let name = name.as_ref();
                dictionaries.swap_remove(name);
            }
        });
        Ok(())
    }

    pub fn delete_dictionaries_by_indexes(&self, indexes: &[usize]) -> Result<(), DBError> {
        let opts = self.options();
        let opts_guard = opts.read();
        let current_profile_ptr = opts_guard
            .get_current_profile()
            .map_err(|e| DBError::from(e))?;
        current_profile_ptr.with_ptr_mut(|prof| {
            let dictionaries = prof.dictionaries_mut();
            for i in indexes {
                dictionaries.swap_remove_index(*i);
            }
        });
        self.update_options().map_err(|e| {
            DBError::Import(crate::utils::errors::ImportError::ExternalImporter(
                e.to_string(),
            ))
        })?;
        self.backend.scanner.clear_caches();

        Ok(())
    }

    pub fn dictionary_summaries(
        &self,
    ) -> Result<Vec<DictionarySummary>, Box<DictionaryDatabaseError>> {
        self.db.get_dictionary_summaries()
    }

    /// Returns a map of dictionary title to raw `styles.css` for all dictionaries with non-empty styles.
    pub fn dictionary_styles(
        &self,
    ) -> Result<std::collections::HashMap<String, String>, Box<DictionaryDatabaseError>> {
        let summaries = self.db.get_dictionary_summaries()?;
        Ok(summaries
            .into_iter()
            .filter(|s| !s.styles.trim().is_empty())
            .map(|s| (s.title, s.styles))
            .collect())
    }

    pub fn dictionary_count(&self) -> Result<usize, Box<DictionaryDatabaseError>> {
        self.db.get_dictionary_count()
    }

    // 1. Remove from database + all profiles in memory
    // 2. Persist updated options to database
    pub fn remove_dictionary(&self, name: &str) -> Result<(), DBError> {
        self.db.remove_dictionary_by_name(name).map_err(|e| {
            DBError::Import(crate::utils::errors::ImportError::ExternalImporter(
                e.to_string(),
            ))
        })?;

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
                    if p.get_main_dictionary() == name {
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

        self.update_options().map_err(|e| {
            DBError::Import(crate::utils::errors::ImportError::ExternalImporter(
                e.to_string(),
            ))
        })?;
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
