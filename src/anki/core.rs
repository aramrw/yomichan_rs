//! # Anki Integration Module
//!
//! This module provides the `DisplayAnki` API to interact with AnkiConnect
//!
//! ## Example 1: Fully Automatic Configuration
//!
//! Picks the first available deck and model + automatically map dictionary fields to Anki fields.
//!
//! ```rust,no_run
//! use yomichan_rs::Yomichan;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let ycd = Yomichan::new("path/to/db.ycd")?;
//! ycd.set_language("ja")?;
//!
//! let display_anki = ycd.anki();
//!
//! // Auto-configure everything
//! display_anki.configure_note_creation_auto()?;
//!
//! // Search and add
//! let res = ycd.search("日本語が好きです")?;
//! let first_entry = &res.segments[0].entries[0];
//!
//! let note_ids = display_anki.add_entry(first_entry, Some("日本語が好きです"))?;
//! println!("Added note ID: {}", note_ids[0]);
//! # Ok(())
//! # }
//! ```
//!
//! ## Example 2: Streamlined Manual Setup
//!
//! Could populate a multi choice & let the user pick exactly which
//! deck, model, and fields to map to:
//!
//! ```rust,no_run
//! use yomichan_rs::{Yomichan, settings::core::FieldIndex};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let ycd = Yomichan::new("path/to/db.ycd")?;
//! // pulls anki maps from open anki connection
//! ycd.anki().update_all_anki_maps()?;
//!
//! // 2. store deck & [Note] model names
//! let decks = ycd.anki().deck_names();
//! let models = ycd.anki().model_names();
//!
//! // 3. Configure via indices
//! ycd.anki().select_deck(0)?;
//! ycd.anki().select_model(0)?;
//!
//! // Map fields by index
//! ycd.anki().set_field_mappings(&[
//!     FieldIndex::Term(0),
//!     FieldIndex::Reading(2),
//!     FieldIndex::Definition(3),
//! ])?;
//! # Ok(())
//! # }
//! ```

use crate::{
    anki::glossary_html::format_glossary_html_with_styles,
    database::DictionaryService,
    settings::core::{
        AnkiFields, AnkiFieldsError, AnkiOptions, AnkiTermFieldType, DecksMap, FieldIndex,
        NoteModelsMap, ProfileError, ProfileResult, YomichanOptions,
    },
    utils::errors::error_helpers,
    Ptr, TermDictionaryEntry,
};
use anki_direct::{
    anki::AnkiQuery,
    error::AnkiResult,
    notes::{Media, MediaBuilder, MediaSource, Note},
    AnkiClient,
};
use getset::Getters;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Important !: ONLY EVER USE parking_lot pointers!

#[derive(thiserror::Error, Debug)]
pub enum DisplayAnkiError {
    #[error("profile error: {0}")]
    Profile(#[from] ProfileError),
    #[error("database error: {0}")]
    Database(String),
    #[error("AnkiConnect error: {0}")]
    AnkiConnect(#[from] anki_direct::error::AnkiError),
    #[error("Model '{0}' not found")]
    ModelNotFound(String),
    #[error("Deck '{0}' not found")]
    DeckNotFound(String),
    #[error("Field index {0} is out of bounds for model '{1}' which has {2} fields.")]
    FieldIndexOutOfBounds(usize, String, usize),
    #[error("Anki fields are uninitialized.")]
    AnkiFieldsUninitialized,
    #[error("No Anki Models found. Please create at least one Note Type in Anki.")]
    NoModelsFound,
    #[error("No Anki Decks found. Please create at least one Deck in Anki.")]
    NoDecksFound,
    #[error("anki fields error: {0}")]
    AnkiFields(#[from] AnkiFieldsError),
    #[error("custom anki error: {0}")]
    Custom(String),
}

#[derive(Clone, Getters)]
#[getset(get = "pub")]
pub struct DisplayAnki {
    client: Ptr<AnkiClient>,
    /// a [Ptr] to the global options
    options: Ptr<YomichanOptions>,
    #[getset(skip)]
    db: Option<Arc<dyn DictionaryService>>,
}

impl std::fmt::Debug for DisplayAnki {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplayAnki")
            .field("client", &self.client)
            .field("options", &self.options)
            .field("has_db", &self.db.is_some())
            .finish()
    }
}

/// Scheduling-derived vocabulary knowledge state for a lemma in Anki.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KnowledgeState {
    #[default]
    Unknown,
    New,
    Learning,
    Review,
    Mature,
}

/// Aggregated Anki scheduling metadata for a lemma across all its cards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LemmaKnowledge {
    pub state: KnowledgeState,
    pub interval: i32,
    pub reps: i32,
    pub lapses: i32,
    pub card_count: usize,
}

/// Formatting style for rendered Anki definition and frequency fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DefinitionFormat {
    #[default]
    Html,
    PlainText,
}

/// Raw media bytes with a filename, attached directly without reading from disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InMemoryMedia {
    pub filename: String,
    pub data: Vec<u8>,
}

/// Media source for an Anki note field: either a file on disk or raw bytes in memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaInput {
    /// Read media bytes from a file path on disk (uses the file's basename as the Anki filename).
    Path(PathBuf),
    /// Attach raw media bytes directly in memory with an explicit filename.
    Bytes(InMemoryMedia),
}

impl MediaInput {
    /// Creates a [`MediaInput::Path`] from a filesystem path.
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        Self::Path(path.into())
    }

    /// Creates a [`MediaInput::Bytes`] from an explicit filename and raw bytes.
    pub fn from_bytes(filename: impl Into<String>, data: Vec<u8>) -> Self {
        Self::Bytes(InMemoryMedia {
            filename: filename.into(),
            data,
        })
    }
}

impl From<PathBuf> for MediaInput {
    fn from(path: PathBuf) -> Self {
        Self::Path(path)
    }
}

impl From<InMemoryMedia> for MediaInput {
    fn from(media: InMemoryMedia) -> Self {
        Self::Bytes(media)
    }
}

/// Options controlling how a [`TermDictionaryEntry`] is converted into an Anki [`Note`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteBuildOptions {
    pub sentence: Option<String>,
    pub definition_format: DefinitionFormat,
    pub definition_override: Option<String>,
    pub term_audio: Option<MediaInput>,
    pub sentence_audio: Option<MediaInput>,
    pub image: Option<MediaInput>,
    pub extra_tags: Vec<String>,
    pub deck_override: Option<String>,
    pub model_override: Option<String>,
    pub allow_duplicates: bool,
}

#[derive(Debug, Deserialize)]
struct NoteModTimeEntry {
    #[serde(rename = "noteId")]
    note_id: isize,
    #[serde(rename = "mod")]
    mod_time: i64,
}

fn pick_latest_modified_note_id(
    entries: &[NoteModTimeEntry],
    fallback_ids: &[isize],
) -> Option<isize> {
    entries
        .iter()
        .max_by_key(|e| (e.mod_time, e.note_id))
        .map(|e| e.note_id)
        .or_else(|| fallback_ids.iter().copied().max())
}

/// Options controlling in-place updates to an existing Anki note's sentence, media, and tags.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteUpdateOptions {
    pub sentence: Option<String>,
    pub term_audio: Option<MediaInput>,
    pub sentence_audio: Option<MediaInput>,
    pub image: Option<MediaInput>,
    pub extra_tags: Vec<String>,
}

/// Summary of an existing Anki note matched by term search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnkiNoteMatch {
    pub note_id: i64,
    pub term: String,
    #[serde(default)]
    pub sentence_preview: Option<String>,
}

/// Replaces global Anki maps while remapping every profile's selected deck/model indices
/// to keep pointing at the same deck/model names when AnkiConnect returns a different ordering.
pub(crate) fn apply_updated_anki_maps(
    opts: &mut YomichanOptions,
    latest_models: NoteModelsMap,
    latest_decks: DecksMap,
) {
    let saved_selections: Vec<(String, Option<String>, Option<String>)> = {
        let global_anki = opts.anki().read();
        opts.profiles()
            .iter()
            .map(|(name, pf_ptr)| {
                let pf = pf_ptr.read();
                let (deck_name, model_name) = match pf.anki_options().anki_fields() {
                    Some(fields) => (
                        global_anki
                            .decks_map()
                            .get_index(*fields.selected_deck())
                            .map(|(k, _)| k.clone()),
                        global_anki
                            .note_models_map()
                            .get_index(*fields.selected_model())
                            .map(|(k, _)| k.clone()),
                    ),
                    None => (None, None),
                };
                (name.clone(), deck_name, model_name)
            })
            .collect()
    };

    {
        let mut global_anki_opts = opts.anki_mut().write();
        *global_anki_opts.note_models_map_mut() = latest_models;
        *global_anki_opts.decks_map_mut() = latest_decks;
    }

    let global_anki = opts.anki().read();
    for (profile_name, deck_name, model_name) in saved_selections {
        let Some(pf_ptr) = opts.profiles().get(&profile_name) else {
            continue;
        };
        let mut pf = pf_ptr.write();
        let Some(fields) = pf.anki_options_mut().anki_fields_mut() else {
            continue;
        };
        if let Some(d_name) = deck_name {
            if let Ok((new_idx, _, _)) = global_anki.find_deck_by_name(&d_name) {
                fields.set_selected_deck(new_idx);
            }
        }
        if let Some(m_name) = model_name {
            if let Ok((new_idx, _, _)) = global_anki.find_model_by_name(&m_name) {
                fields.set_selected_model(new_idx);
            }
        }
    }
}

/// Setup Impl
impl DisplayAnki {
    pub fn new_auto(port: &str, options: Ptr<YomichanOptions>) -> AnkiResult<Self> {
        let client = AnkiClient::new_port(port)?.into();
        let res = Self {
            client,
            options,
            db: None,
        };
        Ok(res)
    }
    pub fn new_sync(port: &str, version: u8, options: Ptr<YomichanOptions>) -> Self {
        Self {
            client: AnkiClient::new_port_version(port, version).into(),
            options,
            db: None,
        }
    }
    pub fn default_latest(options: Ptr<YomichanOptions>) -> Self {
        Self {
            client: AnkiClient::default().into(),
            options,
            db: None,
        }
    }

    pub fn default_latest_with_db(
        options: Ptr<YomichanOptions>,
        db: Arc<dyn DictionaryService>,
    ) -> Self {
        Self {
            client: AnkiClient::default().into(),
            options,
            db: Some(db),
        }
    }

    /// Loads per-dictionary raw `styles.css` from the backing dictionary database, if attached.
    pub fn load_dictionary_styles(&self) -> HashMap<String, String> {
        let Some(db) = &self.db else {
            return HashMap::new();
        };
        db.get_dictionary_summaries()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| !s.styles.trim().is_empty())
            .map(|s| (s.title, s.styles))
            .collect()
    }

    /// Formats all definitions of an entry using dictionary styles from the attached database.
    pub fn format_entry_definitions(
        &self,
        entry: &TermDictionaryEntry,
        format: DefinitionFormat,
    ) -> String {
        match format {
            DefinitionFormat::Html => {
                let styles = self.load_dictionary_styles();
                format_definitions_with_styles(entry, format, &styles)
            }
            DefinitionFormat::PlainText => format_definitions(entry, format),
        }
    }

    /// Updates the AnkiConnect port used by the underlying [`AnkiClient`] and records it
    /// on the currently active profile.
    pub fn set_port(&self, port: &str) {
        *self.client.write_arc() = AnkiClient::new_port_version(port, 6);
        if let Ok(profile_ptr) = self.options.read().get_current_profile() {
            profile_ptr
                .write()
                .anki_options_mut()
                .set_server(port.to_string());
        }
    }
}

impl DisplayAnki {
    /// Executes a closure with immutable access to the current profile's AnkiOptions.
    ///
    /// # Arguments
    ///
    /// * `f` - A closure that takes an `&AnkiOptions` and returns a value of type `R`.
    ///
    /// # Returns
    ///
    /// * `Some(R)` if a profile was found and the closure was executed.
    /// * `None` if the current profile could not be determined.
    pub fn with_anki_options<F, R>(&self, f: F) -> ProfileResult<R>
    where
        F: FnOnce(&AnkiOptions) -> R,
    {
        let opts = self.options.read();
        let pf = opts.get_current_profile()?;
        let profile_guard = pf.read();
        let result = f(&profile_guard.options.anki);
        Ok(result)
    }

    /// Updates in memory [anki_direct::cache::Cache] & [YomichanOptions]
    /// to contain up to date note & deck models while preserving each profile's
    /// chosen deck/model names even if index ordering shifts. Does not persist to db.
    ///
    /// To persist to the database, call [Yomichan::update_options]
    pub fn update_all_anki_maps(&self) -> AnkiResult<()> {
        // --- Phase 1: Fetch Data ---
        let (latest_models, latest_decks) = {
            let mut cache = self.client.write_arc();
            let cache = cache.cache_mut();
            // Fetch (note) models data
            let models_data = cache.models_mut().hydrate()?.get_cache().clone();
            // Fetch deck data
            let decks_data = cache.decks_mut().hydrate_names()?.clone().take_cache();

            (models_data, decks_data)
        };
        let latest_models: NoteModelsMap = latest_models.into();
        let latest_decks: DecksMap = latest_decks.into();

        self.options().with_ptr_mut(|opts: &mut YomichanOptions| {
            apply_updated_anki_maps(opts, latest_models, latest_decks);
        });
        Ok(())
    }

    /// Returns a list of all discovered Anki deck names.
    pub fn deck_names(&self) -> Vec<String> {
        let opts = self.options.read();
        let global_anki = opts.anki().read();
        global_anki.decks_map().keys().cloned().collect()
    }

    /// Returns a list of all discovered Anki note model names.
    pub fn model_names(&self) -> Vec<String> {
        let opts = self.options.read();
        let global_anki = opts.anki().read();
        global_anki.note_models_map().keys().cloned().collect()
    }

    /// Returns a list of field names for a given model index.
    pub fn field_names(&self, model_idx: usize) -> Vec<String> {
        let opts = self.options.read();
        let global_anki = opts.anki().read();
        global_anki
            .get_selected_model(model_idx)
            .map(|(_, details)| details.fields.clone())
            .unwrap_or_default()
    }

    /// Selects an Anki deck by name for the current profile.
    pub fn select_deck_by_name(&self, deck_name: &str) -> Result<(), DisplayAnkiError> {
        let deck_idx = {
            let global_opts = self.options.read();
            let global_anki = global_opts.anki().read();
            let (idx, _, _) = global_anki
                .find_deck_by_name(deck_name)
                .map_err(|_| DisplayAnkiError::DeckNotFound(deck_name.to_string()))?;
            idx
        };
        self.select_deck(deck_idx)
    }

    /// Selects an Anki note model by name for the current profile.
    pub fn select_model_by_name(&self, model_name: &str) -> Result<(), DisplayAnkiError> {
        let model_idx = {
            let global_opts = self.options.read();
            let global_anki = global_opts.anki().read();
            let (idx, _, _) = global_anki
                .find_model_by_name(model_name)
                .map_err(|_| DisplayAnkiError::ModelNotFound(model_name.to_string()))?;
            idx
        };
        self.select_model(model_idx)
    }

    /// Selects an Anki deck by its index for the current profile.
    pub fn select_deck(&self, deck_idx: usize) -> Result<(), DisplayAnkiError> {
        let profile_ptr = self.options.read().get_current_profile()?;
        let mut profile_guard = profile_ptr.write();
        let anki_fields = profile_guard.anki_options_mut().anki_fields_mut();

        if let Some(fields) = anki_fields {
            fields.set_selected_deck(deck_idx);
        } else {
            let mut new_fields = AnkiFields::default();
            new_fields.set_selected_deck(deck_idx);
            profile_guard
                .anki_options_mut()
                .set_anki_fields(Some(new_fields));
        }
        Ok(())
    }

    /// Selects an Anki note model by its index for the current profile.
    pub fn select_model(&self, model_idx: usize) -> Result<(), DisplayAnkiError> {
        let profile_ptr = self.options.read().get_current_profile()?;
        let mut profile_guard = profile_ptr.write();
        let anki_fields = profile_guard.anki_options_mut().anki_fields_mut();

        if let Some(fields) = anki_fields {
            fields.set_selected_model(model_idx);
        } else {
            let mut new_fields = AnkiFields::default();
            new_fields.set_selected_model(model_idx);
            profile_guard
                .anki_options_mut()
                .set_anki_fields(Some(new_fields));
        }
        Ok(())
    }

    /// Sets the field mappings for the current profile.
    pub fn set_field_mappings(&self, mappings: &[FieldIndex]) -> Result<(), DisplayAnkiError> {
        let profile_ptr = self.options.read().get_current_profile()?;
        let mut profile_guard = profile_ptr.write();

        // We need the model details to convert indices to names.
        let model_details = {
            let anki_opts = profile_guard.anki_options();
            let selected_model_idx = anki_opts
                .anki_fields()
                .as_ref()
                .map(|f| *f.selected_model())
                .unwrap_or(0);

            let global_opts = self.options.read();
            let global_anki_opts = global_opts.anki().read();
            let (_, details) = global_anki_opts.get_selected_model(selected_model_idx)?;
            details.clone()
        };

        let persistent_fields = AnkiTermFieldType::from_field_indices(mappings, &model_details)?;
        let anki_fields = profile_guard.anki_options_mut().anki_fields_mut();

        if let Some(fields) = anki_fields {
            fields.set_fields(persistent_fields);
        } else {
            let mut new_fields = AnkiFields::default();
            new_fields.set_fields(persistent_fields);
            profile_guard
                .anki_options_mut()
                .set_anki_fields(Some(new_fields));
        }
        Ok(())
    }

    /// Sets the Anki tags for the current profile.
    pub fn set_tags(&self, tags: Vec<String>) -> Result<(), DisplayAnkiError> {
        let profile_ptr = self.options.read().get_current_profile()?;
        let mut profile_guard = profile_ptr.write();
        profile_guard.anki_options_mut().set_tags(tags);
        Ok(())
    }

    /// Returns the Anki tags configured on the current profile.
    pub fn tags(&self) -> Result<Vec<String>, DisplayAnkiError> {
        Ok(self.with_anki_options(|opts| opts.tags().clone())?)
    }

    /// Returns `true` if the active profile has an Anki field mapped to [`AnkiTermFieldType::TermAudio`].
    pub fn has_term_audio_mapping(&self) -> bool {
        self.with_anki_options(|opts| {
            opts.anki_fields().as_ref().is_some_and(|fields| {
                fields
                    .fields()
                    .iter()
                    .any(|f| matches!(f, AnkiTermFieldType::TermAudio(_)))
            })
        })
        .unwrap_or(false)
    }

    /// Builds a note from a dictionary entry and adds it to Anki.
    pub fn add_entry(
        &self,
        entry: &TermDictionaryEntry,
        sentence: Option<&str>,
    ) -> Result<Vec<usize>, DisplayAnkiError> {
        let note = self.build_note_from_entry(entry, sentence)?;
        let ids = self.client.read().notes().add_notes(&[note])?;
        Ok(ids.into_iter().map(|id| id as usize).collect())
    }

    /// Adds one or more pre-built notes to Anki, returning `None` for duplicates/rejected entries.
    pub fn add_notes(&self, notes: &[Note]) -> Result<Vec<Option<isize>>, DisplayAnkiError> {
        if notes.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self.client.read().notes().add_notes_allow_partial(notes)?)
    }

    /// Adds pre-built notes to Anki, optionally forcing `allowDuplicate = true` on each note
    /// so duplicates are created as new notes rather than rejected or overwritten.
    pub fn add_notes_with_options(
        &self,
        notes: &[Note],
        allow_duplicates: bool,
    ) -> Result<Vec<Option<isize>>, DisplayAnkiError> {
        if !allow_duplicates {
            return self.add_notes(notes);
        }
        let mut adjusted = notes.to_vec();
        for note in &mut adjusted {
            note.set_allow_duplicate(true);
        }
        self.add_notes(&adjusted)
    }

    /// Returns the newest Anki note ID created in the last day (`added:1`), if any.
    pub fn find_latest_note_id(&self) -> Result<Option<isize>, DisplayAnkiError> {
        let ids = self
            .client
            .read()
            .notes()
            .find_notes(AnkiQuery::from("added:1"))?;
        Ok(ids.into_iter().max())
    }

    /// Returns the most recently updated (added or edited in the last day) Anki note ID, if any.
    pub fn find_latest_updated_note_id(&self) -> Result<Option<isize>, DisplayAnkiError> {
        let client = self.client.read();
        let notes = client.notes();
        let ids = notes.find_notes(AnkiQuery::from("added:1 or edited:1"))?;
        if ids.is_empty() {
            return Ok(None);
        }
        if ids.len() == 1 {
            return Ok(ids.into_iter().next());
        }
        let payload = anki_direct::generic::GenericRequestBuilder::default()
            .action("notesModTime".into())
            .version(notes.version)
            .params(Some(serde_json::json!({ "notes": ids })))
            .build()
            .unwrap();
        match notes.post_generic_request::<Vec<NoteModTimeEntry>>(payload) {
            Ok(entries) => Ok(pick_latest_modified_note_id(&entries, &ids)),
            Err(_) => Ok(ids.into_iter().max()),
        }
    }

    /// Builds the `updateNoteFields` JSON payload and normalized tag list for `note_id`.
    fn build_update_note_payload(
        &self,
        note_id: isize,
        opts: &NoteUpdateOptions,
    ) -> Result<(Option<serde_json::Value>, Vec<String>), DisplayAnkiError> {
        let field_mappings = {
            let profile = self.options.read().get_current_profile()?;
            let profile_guard = profile.read();
            let anki_opts = profile_guard.anki_options();
            let anki_fields = anki_opts
                .anki_fields()
                .as_ref()
                .ok_or(DisplayAnkiError::AnkiFieldsUninitialized)?;
            anki_fields.fields().clone()
        };

        let mut fields = serde_json::Map::new();
        let mut audios: Vec<Media> = Vec::new();
        let mut pictures: Vec<Media> = Vec::new();

        for mapping in &field_mappings {
            match mapping {
                AnkiTermFieldType::Sentence(field_name) => {
                    if let Some(s) = opts
                        .sentence
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        fields.insert(field_name.clone(), serde_json::Value::String(s.to_string()));
                    }
                }
                AnkiTermFieldType::TermAudio(field_name) => {
                    if let Some(input) = &opts.term_audio {
                        let mut media = attach_media(input, field_name)?;
                        media.data(None)?;
                        audios.push(media);
                        fields.insert(field_name.clone(), serde_json::Value::String(String::new()));
                    }
                }
                AnkiTermFieldType::SentenceAudio(field_name) => {
                    if let Some(input) = &opts.sentence_audio {
                        let mut media = attach_media(input, field_name)?;
                        media.data(None)?;
                        audios.push(media);
                        fields.insert(field_name.clone(), serde_json::Value::String(String::new()));
                    }
                }
                AnkiTermFieldType::Image(field_name) => {
                    if let Some(input) = &opts.image {
                        let mut media = attach_media(input, field_name)?;
                        media.data(None)?;
                        pictures.push(media);
                        fields.insert(field_name.clone(), serde_json::Value::String(String::new()));
                    }
                }
                _ => {}
            }
        }

        let mut seen_tags = HashSet::new();
        let clean_tags: Vec<String> = opts
            .extra_tags
            .iter()
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join("_"))
            .filter(|t| !t.is_empty() && seen_tags.insert(t.clone()))
            .collect();

        if fields.is_empty() && audios.is_empty() && pictures.is_empty() && clean_tags.is_empty() {
            return Err(DisplayAnkiError::Custom(
                "No matching sentence, audio, image fields, or tags to update.".to_string(),
            ));
        }

        let note_payload = if !fields.is_empty() || !audios.is_empty() || !pictures.is_empty() {
            let mut note_obj = serde_json::Map::new();
            note_obj.insert("id".to_string(), serde_json::json!(note_id));
            note_obj.insert("fields".to_string(), serde_json::Value::Object(fields));
            if !audios.is_empty() {
                note_obj.insert("audio".to_string(), serde_json::to_value(&audios).unwrap());
            }
            if !pictures.is_empty() {
                note_obj.insert("picture".to_string(), serde_json::to_value(&pictures).unwrap());
            }
            Some(serde_json::json!({ "note": note_obj }))
        } else {
            None
        };

        Ok((note_payload, clean_tags))
    }

    /// Updates an existing Anki note's mapped sentence, sentence audio, image, and tags via
    /// AnkiConnect (`updateNoteFields` and `addTags`).
    pub fn update_note_media_and_sentence(
        &self,
        note_id: isize,
        opts: &NoteUpdateOptions,
    ) -> Result<(), DisplayAnkiError> {
        let (note_payload, clean_tags) = self.build_update_note_payload(note_id, opts)?;
        let client = self.client.read();
        let notes = client.notes();

        if let Some(params) = note_payload {
            let payload = anki_direct::generic::GenericRequestBuilder::default()
                .action("updateNoteFields".into())
                .version(notes.version)
                .params(Some(params))
                .build()
                .unwrap();
            notes.post_generic_request::<serde_json::Value>(payload)?;
        }

        if !clean_tags.is_empty() {
            let params = serde_json::json!({
                "notes": [note_id],
                "tags": clean_tags.join(" "),
            });
            let payload = anki_direct::generic::GenericRequestBuilder::default()
                .action("addTags".into())
                .version(notes.version)
                .params(Some(params))
                .build()
                .unwrap();
            notes.post_generic_request::<serde_json::Value>(payload)?;
        }

        Ok(())
    }

    /// Searches Anki for notes in the active profile's deck whose mapped `Term` field
    /// matches `term` (case-insensitively, exact-case and newest notes ranked first).
    pub fn find_notes_by_term(&self, term: &str) -> Result<Vec<AnkiNoteMatch>, DisplayAnkiError> {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let (deck_name, term_field_name, sentence_field_name) = {
            let profile = self.options.read().get_current_profile()?;
            let profile_guard = profile.read();
            let anki_opts = profile_guard.anki_options();
            let anki_fields = anki_opts
                .anki_fields()
                .as_ref()
                .ok_or(DisplayAnkiError::AnkiFieldsUninitialized)?;
            let term_field = anki_fields
                .fields()
                .iter()
                .find_map(|f| match f {
                    AnkiTermFieldType::Term(name) => Some(name.clone()),
                    _ => None,
                })
                .ok_or_else(|| {
                    DisplayAnkiError::Custom(
                        "No Term field mapping configured for the active Anki profile."
                            .to_string(),
                    )
                })?;
            let sentence_field = anki_fields.fields().iter().find_map(|f| match f {
                AnkiTermFieldType::Sentence(name) => Some(name.clone()),
                _ => None,
            });
            let deck = self
                .deck_names()
                .get(*anki_fields.selected_deck())
                .cloned()
                .unwrap_or_default();
            (deck, term_field, sentence_field)
        };

        let escape_anki = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let term_clause = format!("{term_field_name}:\"{}\"", escape_anki(trimmed));
        let query = if !deck_name.is_empty() {
            format!("deck:\"{}\" {}", escape_anki(&deck_name), term_clause)
        } else {
            term_clause
        };

        let client = self.client.read();
        let mut note_ids = client.notes().find_notes(AnkiQuery::from(query.as_str()))?;
        if note_ids.is_empty() {
            return Ok(Vec::new());
        }
        note_ids.sort_unstable_by(|a, b| b.cmp(a));
        note_ids.truncate(25);
        let infos = client.notes().get_notes_infos(&note_ids)?;

        Ok(filter_and_sort_note_matches(
            &infos,
            trimmed,
            &term_field_name,
            sentence_field_name.as_deref(),
        ))
    }

    /// Builds the `updateNoteFields` JSON payload and normalized tag list for overwriting
    /// all non-`Term` mapped fields on `note_id`.
    pub fn build_overwrite_note_payload(
        &self,
        note_id: isize,
        entry: &TermDictionaryEntry,
        opts: &NoteBuildOptions,
    ) -> Result<(Option<serde_json::Value>, Vec<String>), DisplayAnkiError> {
        let (base_tags, field_mappings) = {
            let profile = self.options.read().get_current_profile()?;
            let profile_guard = profile.read();
            let anki_opts = profile_guard.anki_options();
            let anki_fields = anki_opts
                .anki_fields()
                .as_ref()
                .ok_or(DisplayAnkiError::AnkiFieldsUninitialized)?;
            (anki_opts.tags().clone(), anki_fields.fields().clone())
        };

        let mut fields = serde_json::Map::new();
        let mut audios: Vec<Media> = Vec::new();
        let mut pictures: Vec<Media> = Vec::new();

        for mapping in &field_mappings {
            match mapping {
                AnkiTermFieldType::Term(_) => {}
                AnkiTermFieldType::Reading(field_name) => {
                    let value = format_headword_readings(entry);
                    fields.insert(field_name.clone(), serde_json::Value::String(value));
                }
                AnkiTermFieldType::Definition(field_name) => {
                    let value = match &opts.definition_override {
                        Some(custom) => custom.clone(),
                        None => self.format_entry_definitions(entry, opts.definition_format),
                    };
                    fields.insert(field_name.clone(), serde_json::Value::String(value));
                }
                AnkiTermFieldType::Sentence(field_name) => {
                    let value = opts.sentence.clone().unwrap_or_default();
                    fields.insert(field_name.clone(), serde_json::Value::String(value));
                }
                AnkiTermFieldType::Frequency(field_name) => {
                    let value = format_frequencies(entry, opts.definition_format);
                    fields.insert(field_name.clone(), serde_json::Value::String(value));
                }
                AnkiTermFieldType::Deinflections(field_name) => {
                    let value = format_deinflections(entry, opts.definition_format);
                    fields.insert(field_name.clone(), serde_json::Value::String(value));
                }
                AnkiTermFieldType::TermAudio(field_name) => {
                    fields.insert(field_name.clone(), serde_json::Value::String(String::new()));
                    if let Some(input) = &opts.term_audio {
                        let mut media = attach_media(input, field_name)?;
                        media.data(None)?;
                        audios.push(media);
                    }
                }
                AnkiTermFieldType::SentenceAudio(field_name) => {
                    fields.insert(field_name.clone(), serde_json::Value::String(String::new()));
                    if let Some(input) = &opts.sentence_audio {
                        let mut media = attach_media(input, field_name)?;
                        media.data(None)?;
                        audios.push(media);
                    }
                }
                AnkiTermFieldType::Image(field_name) => {
                    fields.insert(field_name.clone(), serde_json::Value::String(String::new()));
                    if let Some(input) = &opts.image {
                        let mut media = attach_media(input, field_name)?;
                        media.data(None)?;
                        pictures.push(media);
                    }
                }
            }
        }

        let mut seen_tags = HashSet::new();
        let clean_tags: Vec<String> = base_tags
            .into_iter()
            .chain(opts.extra_tags.iter().cloned())
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join("_"))
            .filter(|t| !t.is_empty() && seen_tags.insert(t.clone()))
            .collect();

        if fields.is_empty() && audios.is_empty() && pictures.is_empty() && clean_tags.is_empty() {
            return Err(DisplayAnkiError::Custom(
                "No non-term fields or tags configured to overwrite.".to_string(),
            ));
        }

        let note_payload = if !fields.is_empty() || !audios.is_empty() || !pictures.is_empty() {
            let mut note_obj = serde_json::Map::new();
            note_obj.insert("id".to_string(), serde_json::json!(note_id));
            note_obj.insert("fields".to_string(), serde_json::Value::Object(fields));
            if !audios.is_empty() {
                note_obj.insert("audio".to_string(), serde_json::to_value(&audios).unwrap());
            }
            if !pictures.is_empty() {
                note_obj.insert("picture".to_string(), serde_json::to_value(&pictures).unwrap());
            }
            Some(serde_json::json!({ "note": note_obj }))
        } else {
            None
        };

        Ok((note_payload, clean_tags))
    }

    /// Overwrites all non-`Term` mapped fields on an existing Anki note via AnkiConnect
    /// (`updateNoteFields` and `addTags`), preserving the note's `Term` field and SRS scheduling.
    pub fn overwrite_note_preserving_term(
        &self,
        note_id: isize,
        entry: &TermDictionaryEntry,
        opts: &NoteBuildOptions,
    ) -> Result<(), DisplayAnkiError> {
        let (note_payload, clean_tags) = self.build_overwrite_note_payload(note_id, entry, opts)?;
        let client = self.client.read();
        let notes = client.notes();

        if let Some(params) = note_payload {
            let payload = anki_direct::generic::GenericRequestBuilder::default()
                .action("updateNoteFields".into())
                .version(notes.version)
                .params(Some(params))
                .build()
                .unwrap();
            notes.post_generic_request::<serde_json::Value>(payload)?;
        }

        if !clean_tags.is_empty() {
            let params = serde_json::json!({
                "notes": [note_id],
                "tags": clean_tags.join(" "),
            });
            let payload = anki_direct::generic::GenericRequestBuilder::default()
                .action("addTags".into())
                .version(notes.version)
                .params(Some(params))
                .build()
                .unwrap();
            notes.post_generic_request::<serde_json::Value>(payload)?;
        }

        Ok(())
    }

    /// Returns `(deck_name, term_field_name)` for the active profile when Anki fields
    /// and a `Term` mapping are configured (`deck_name` is empty if no deck is selected).
    pub fn active_term_cache_scope(&self) -> Option<(String, String)> {
        let profile = self.options.read().get_current_profile().ok()?;
        let profile_guard = profile.read();
        let anki_opts = profile_guard.anki_options();
        let anki_fields = anki_opts.anki_fields().as_ref()?;
        let term_field = anki_fields.fields().iter().find_map(|f| match f {
            AnkiTermFieldType::Term(name) => Some(name.clone()),
            _ => None,
        })?;
        let deck = self
            .deck_names()
            .get(*anki_fields.selected_deck())
            .cloned()
            .unwrap_or_default();
        Some((deck, term_field))
    }

    fn collect_terms_from_query(
        &self,
        query: &str,
        term_field_name: &str,
    ) -> Result<HashSet<String>, DisplayAnkiError> {
        let client = self.client.read();
        let note_ids = client.notes().find_notes(AnkiQuery::from(query))?;
        let mut existing = HashSet::new();
        for chunk in note_ids.chunks(500) {
            let infos = client.notes().get_notes_infos(chunk)?;
            for info in infos {
                if let Some(field) = info.fields.get(term_field_name) {
                    let cleaned = strip_html_tags(&field.value).trim().to_string();
                    if !cleaned.is_empty() {
                        existing.insert(cleaned.to_lowercase());
                        existing.insert(cleaned);
                    }
                }
            }
        }
        Ok(existing)
    }

    /// Fetches all existing values of the active profile's mapped Term field from AnkiConnect.
    ///
    /// Returns `Ok(None)` when Anki fields or a `Term` field mapping are not yet configured.
    pub fn fetch_all_existing_terms(
        &self,
    ) -> Result<Option<(String, String, HashSet<String>)>, DisplayAnkiError> {
        let Some((deck_name, term_field_name)) = self.active_term_cache_scope() else {
            return Ok(None);
        };

        let escape_anki = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let query = if !deck_name.is_empty() {
            format!("deck:\"{}\"", escape_anki(&deck_name))
        } else {
            format!("{}:*", term_field_name)
        };

        let existing = self.collect_terms_from_query(&query, &term_field_name)?;
        Ok(Some((deck_name, term_field_name, existing)))
    }

    /// Checks AnkiConnect in a single batched `findNotes` + `notesInfo` pass to determine
    /// which of `terms` already exist in the active profile's mapped Term field.
    ///
    /// Returns a set containing both exact trimmed values and lowercased values for case-insensitive
    /// matching across Japanese and European languages. Returns an empty set if Anki fields are
    /// not yet configured.
    pub fn find_existing_terms(&self, terms: &[String]) -> Result<HashSet<String>, DisplayAnkiError> {
        let mut unique_terms: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for t in terms {
            let trimmed = t.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                unique_terms.push(trimmed.to_string());
            }
        }
        if unique_terms.is_empty() {
            return Ok(HashSet::new());
        }

        let Some((deck_name, term_field_name)) = self.active_term_cache_scope() else {
            return Ok(HashSet::new());
        };

        let escape_anki = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let clauses: Vec<String> = unique_terms
            .iter()
            .map(|t| format!("{}:\"{}\"", term_field_name, escape_anki(t)))
            .collect();
        let joined = format!("({})", clauses.join(" OR "));
        let query = if !deck_name.is_empty() {
            format!("deck:\"{}\" {}", escape_anki(&deck_name), joined)
        } else {
            joined
        };

        self.collect_terms_from_query(&query, &term_field_name)
    }

    /// Opens Anki's Card Browser filtered to notes matching `term` via AnkiConnect's `guiBrowse`.
    pub fn gui_browse_term(&self, term: &str) -> Result<Vec<i64>, DisplayAnkiError> {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let (term_field_name, deck_name) = {
            let profile = self.options.read().get_current_profile()?;
            let profile_guard = profile.read();
            let anki_opts = profile_guard.anki_options();
            let term_field = anki_opts.anki_fields().as_ref().and_then(|fields| {
                fields.fields().iter().find_map(|f| match f {
                    AnkiTermFieldType::Term(name) => Some(name.clone()),
                    _ => None,
                })
            });
            let deck = anki_opts
                .anki_fields()
                .as_ref()
                .and_then(|fields| self.deck_names().get(*fields.selected_deck()).cloned());
            (term_field, deck)
        };

        let escape_anki = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let term_clause = match term_field_name {
            Some(field) if !field.is_empty() => format!("{}:\"{}\"", field, escape_anki(trimmed)),
            _ => format!("\"{}\"", escape_anki(trimmed)),
        };
        let query = match deck_name {
            Some(deck) if !deck.is_empty() => {
                format!("deck:\"{}\" {}", escape_anki(&deck), term_clause)
            }
            _ => term_clause,
        };

        let payload = anki_direct::generic::GenericRequestBuilder::default()
            .action("guiBrowse".into())
            .version(6)
            .params(Some(serde_json::json!({ "query": query })))
            .build()
            .map_err(|e| DisplayAnkiError::Custom(format!("Failed to build guiBrowse request: {e}")))?;

        let note_ids: Vec<i64> = self.client.read().post_generic_request(payload)?;
        Ok(note_ids)
    }

    /// Queries Anki for notes matching `query` and returns all non-empty values for `field_name`.
    pub fn find_field_values(
        &self,
        query: &str,
        field_name: &str,
    ) -> Result<Vec<String>, DisplayAnkiError> {
        let client = self.client.read();
        let note_ids = client.notes().find_notes(AnkiQuery::from(query))?;
        if note_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut values = Vec::new();
        for chunk in note_ids.chunks(500) {
            let infos = client.notes().get_notes_infos(chunk)?;
            for info in infos {
                if let Some(field) = info.fields.get(field_name) {
                    let trimmed = field.value.trim();
                    if !trimmed.is_empty() {
                        values.push(trimmed.to_string());
                    }
                }
            }
        }
        Ok(values)
    }

    /// Queries Anki via `findCards` + `cardsInfo`, mapping each card's target `field_name`
    /// (normalized lowercase, HTML stripped) to its aggregated [`LemmaKnowledge`].
    pub fn fetch_knowledge_map(
        &self,
        query: &str,
        field_name: &str,
    ) -> Result<HashMap<String, LemmaKnowledge>, DisplayAnkiError> {
        let client = self.client.read();
        let card_ids = client.cards().find_cards(AnkiQuery::from(query))?;
        if card_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let mut map: HashMap<String, LemmaKnowledge> = HashMap::new();
        for chunk in card_ids.chunks(500) {
            let cards = client.cards().cards_info(chunk)?;
            for card in cards {
                let Some(field) = card.fields.get(field_name) else {
                    continue;
                };
                let cleaned = strip_html_tags(&field.value);
                let lemma_lower = cleaned.trim().to_lowercase();
                if lemma_lower.is_empty() {
                    continue;
                }

                // Suspended unreviewed/learning cards should not count as known.
                let state = if card.queue == -1 {
                    if card.card_type == 2 && card.interval >= 21 {
                        KnowledgeState::Mature
                    } else {
                        continue;
                    }
                } else if card.card_type == 2 && card.interval >= 21 {
                    KnowledgeState::Mature
                } else if card.card_type == 2 {
                    KnowledgeState::Review
                } else if card.card_type == 1 || card.card_type == 3 {
                    KnowledgeState::Learning
                } else {
                    KnowledgeState::New
                };

                map.entry(lemma_lower)
                    .and_modify(|existing| {
                        if state > existing.state {
                            existing.state = state;
                        }
                        existing.interval = existing.interval.max(card.interval);
                        existing.reps = existing.reps.max(card.reps);
                        existing.lapses = existing.lapses.max(card.lapses);
                        existing.card_count += 1;
                    })
                    .or_insert(LemmaKnowledge {
                        state,
                        interval: card.interval,
                        reps: card.reps,
                        lapses: card.lapses,
                        card_count: 1,
                    });
            }
        }
        Ok(map)
    }

    /// Serializes notes to a JSON file so they can be inspected, edited, or pushed later.
    pub fn save_notes(path: impl AsRef<Path>, notes: &[Note]) -> Result<(), DisplayAnkiError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| DisplayAnkiError::Custom(format!("Failed to create parent dir: {e}")))?;
            }
        }
        let file = std::fs::File::create(path)
            .map_err(|e| DisplayAnkiError::Custom(format!("Failed to create {}: {e}", path.display())))?;
        serde_json::to_writer_pretty(file, notes)
            .map_err(|e| DisplayAnkiError::Custom(format!("Failed to serialize notes: {e}")))?;
        Ok(())
    }

    /// Loads previously saved notes from a JSON file.
    pub fn load_notes(path: impl AsRef<Path>) -> Result<Vec<Note>, DisplayAnkiError> {
        let path = path.as_ref();
        let file = std::fs::File::open(path)
            .map_err(|e| DisplayAnkiError::Custom(format!("Failed to open {}: {e}", path.display())))?;
        let notes: Vec<Note> = serde_json::from_reader(file)
            .map_err(|e| DisplayAnkiError::Custom(format!("Failed to parse notes JSON: {e}")))?;
        Ok(notes)
    }

    /// Builds a [`Note`] in memory from a dictionary entry using the active profile's field mappings.
    pub fn build_note(
        &self,
        entry: &TermDictionaryEntry,
        opts: &NoteBuildOptions,
    ) -> Result<Note, DisplayAnkiError> {
        let (model_name, deck_name, base_tags, field_mappings) = {
            let profile = self.options.read().get_current_profile()?;
            let profile_guard = profile.read();
            let anki_opts = profile_guard.anki_options();
            let anki_fields = anki_opts
                .anki_fields()
                .as_ref()
                .ok_or(DisplayAnkiError::AnkiFieldsUninitialized)?;

            let tags = anki_opts.tags().clone();
            let field_mappings = anki_fields.fields().clone();

            let (model_name_owned, deck_name_owned) = {
                let global_opts = self.options.read();
                let global_anki_opts = global_opts.anki().read();

                let model_name = match &opts.model_override {
                    Some(m) => m.clone(),
                    None => global_anki_opts
                        .get_selected_model(*anki_fields.selected_model())?
                        .0
                        .to_string(),
                };
                let deck_name = match &opts.deck_override {
                    Some(d) => d.clone(),
                    None => global_anki_opts
                        .get_selected_deck(*anki_fields.selected_deck())?
                        .0
                        .to_string(),
                };
                (model_name, deck_name)
            };

            (model_name_owned, deck_name_owned, tags, field_mappings)
        };

        let mut note_builder = anki_direct::notes::NoteBuilder::default();
        note_builder.model_name(model_name).deck_name(deck_name);

        let mut audios: Vec<Media> = Vec::new();
        let mut pictures: Vec<Media> = Vec::new();

        for mapping in &field_mappings {
            match mapping {
                AnkiTermFieldType::Term(field_name) => {
                    let value = format_headword_terms(entry);
                    note_builder.field(field_name, &value);
                }
                AnkiTermFieldType::Reading(field_name) => {
                    let value = format_headword_readings(entry);
                    note_builder.field(field_name, &value);
                }
                AnkiTermFieldType::Definition(field_name) => {
                    let value = match &opts.definition_override {
                        Some(custom) => custom.clone(),
                        None => self.format_entry_definitions(entry, opts.definition_format),
                    };
                    note_builder.field(field_name, &value);
                }
                AnkiTermFieldType::Sentence(field_name) => {
                    if let Some(s) = &opts.sentence {
                        note_builder.field(field_name, s);
                    }
                }
                AnkiTermFieldType::Frequency(field_name) => {
                    let value = format_frequencies(entry, opts.definition_format);
                    if !value.is_empty() {
                        note_builder.field(field_name, &value);
                    }
                }
                AnkiTermFieldType::Deinflections(field_name) => {
                    let value = format_deinflections(entry, opts.definition_format);
                    if !value.is_empty() {
                        note_builder.field(field_name, &value);
                    }
                }
                AnkiTermFieldType::TermAudio(field_name) => {
                    if let Some(input) = &opts.term_audio {
                        audios.push(attach_media(input, field_name)?);
                    }
                }
                AnkiTermFieldType::SentenceAudio(field_name) => {
                    if let Some(input) = &opts.sentence_audio {
                        audios.push(attach_media(input, field_name)?);
                    }
                }
                AnkiTermFieldType::Image(field_name) => {
                    if let Some(input) = &opts.image {
                        pictures.push(attach_media(input, field_name)?);
                    }
                }
            }
        }

        if !audios.is_empty() {
            note_builder.audios(audios);
        }
        if !pictures.is_empty() {
            note_builder.pictures(pictures);
        }

        let mut seen_tags = HashSet::new();
        let merged_tags: Vec<String> = base_tags
            .into_iter()
            .chain(opts.extra_tags.iter().cloned())
            .filter(|t| !t.is_empty() && seen_tags.insert(t.clone()))
            .collect();
        note_builder.tags(merged_tags);

        let mut note = note_builder.build()?;
        if opts.allow_duplicates {
            note.set_allow_duplicate(true);
        }
        Ok(note)
    }

    pub fn build_note_from_entry(
        &self,
        entry: &TermDictionaryEntry,
        sentence: Option<&str>,
    ) -> Result<Note, DisplayAnkiError> {
        let opts = NoteBuildOptions {
            sentence: sentence.map(ToOwned::to_owned),
            ..Default::default()
        };
        self.build_note(entry, &opts)
    }

    /// Configures note creation options by human-readable model, deck, and field names.
    ///
    /// When `sync` is `true` (or cached Anki maps are empty), refreshes model/deck maps from AnkiConnect first.
    pub fn configure_note_creation_by_names(
        &self,
        model_name: &str,
        deck_name: &str,
        field_mappings: &[AnkiTermFieldType],
        sync: bool,
    ) -> Result<(), DisplayAnkiError> {
        let needs_sync = sync || {
            let opts = self.options.read();
            let anki = opts.anki().read();
            anki.note_models_map().is_empty() || anki.decks_map().is_empty()
        };
        if needs_sync {
            self.update_all_anki_maps()?;
        }

        let (model_idx, model_details, deck_idx) = {
            let global_opts_guard = self.options.read();
            let global_anki_opts = global_opts_guard.anki().read();

            let (model_idx, _, details) = global_anki_opts
                .find_model_by_name(model_name)
                .map_err(|_| DisplayAnkiError::ModelNotFound(model_name.to_string()))?;

            let (deck_idx, _, _) = global_anki_opts
                .find_deck_by_name(deck_name)
                .map_err(|_| DisplayAnkiError::DeckNotFound(deck_name.to_string()))?;

            (model_idx, details.clone(), deck_idx)
        };

        AnkiTermFieldType::validate_for_model(field_mappings, &model_details)?;

        let mut new_anki_fields_config = AnkiFields::default();
        new_anki_fields_config
            .set_fields(field_mappings.to_vec())
            .set_selected_model(model_idx)
            .set_selected_deck(deck_idx);

        let profile_ptr = self.options.read().get_current_profile()?;
        let mut profile_guard = profile_ptr.write();
        profile_guard
            .anki_options_mut()
            .set_anki_fields(Some(new_anki_fields_config));

        Ok(())
    }

    /// Configures note creation options for the current profile in one go.
    ///
    /// This helper function simplifies the process of setting up Anki note generation.
    /// It handles:
    /// 1. Ensuring the latest model and deck information is fetched from Anki.
    /// 2. Resolving human-readable model and deck names into the internal indices Anki uses.
    /// 3. Validating and converting user-defined field mappings (`FieldIndex`) into the
    ///    persistent `AnkiTermFieldType` format.
    /// 4. Saving this configuration to the currently active profile.
    ///
    /// # Arguments
    /// * `model_name`: The name of the Anki Note Type (e.g., "Basic", "Japanese").
    /// * `deck_name`: The name of the Anki Deck (e.g., "Default", "Japanese::Vocabulary").
    /// * `field_mappings`: A slice defining how dictionary data (Term, Reading, etc.)
    ///   maps to the fields of the chosen model, specified by index.
    ///
    /// # Errors
    /// Returns an error if the model or deck names are not found, if a field index
    /// is out of bounds for the given model, or if there's an issue accessing the profile.
    pub fn configure_note_creation(
        &self,
        model_name: &str,
        deck_name: &str,
        field_mappings: &[FieldIndex],
    ) -> Result<(), DisplayAnkiError> {
        // Step 1: Ensure all Anki data is up-to-date.
        self.update_all_anki_maps()?;

        // Step 2: Resolve names to indices and get model details.
        // This is done in a scoped block to release the read lock quickly.
        let (model_idx, model_details, deck_idx) = {
            let global_opts_guard = self.options.read();
            let global_anki_opts = global_opts_guard.anki().read();

            // Find the model by name to get its index and details.
            let (idx, _, details) = global_anki_opts
                .find_model_by_name(model_name)
                .map_err(|_| DisplayAnkiError::ModelNotFound(model_name.to_string()))?;
            let model_idx = idx;
            let model_details = details.clone(); // Clone to use outside the lock.

            // Find the deck by name to get its index.
            let (idx, _, _) = global_anki_opts
                .find_deck_by_name(deck_name)
                .map_err(|_| DisplayAnkiError::DeckNotFound(deck_name.to_string()))?;
            let deck_idx = idx;

            (model_idx, model_details, deck_idx)
        };

        // Step 3: Create the persistent, name-based field mappings.
        let persistent_fields =
            AnkiTermFieldType::from_field_indices(field_mappings, &model_details)?;
        // Step 4: Create the final AnkiFields configuration object.
        let mut new_anki_fields_config = AnkiFields::default();
        new_anki_fields_config
            .set_fields(persistent_fields)
            .set_selected_model(model_idx)
            .set_selected_deck(deck_idx);

        // Step 5: Save the configuration to the current profile. This requires a write lock.
        let profile_ptr = self.options.read().get_current_profile()?;
        let mut profile_guard = profile_ptr.write();
        profile_guard
            .anki_options_mut()
            .set_anki_fields(Some(new_anki_fields_config));

        Ok(())
    }

    /// Configures note creation using the first available model and deck found in Anki.
    ///
    /// helper for quickly setting up tests or new profiles without needing
    /// to know the exact names  the models Anki models or decks. It will:
    /// 1. Fetch the latest Anki data.
    /// 2. Select the very first model and deck returned by Anki (index 0).
    /// 3. Apply the given `field_mappings` to that model.
    /// 4. Save the configuration.
    ///
    /// # Arguments
    /// * `field_mappings`: A slice defining how dictionary data maps to the fields
    ///   of the *first available model*, specified by index.
    ///
    /// # Errors
    /// Returns an error if no models or decks are found in Anki, or if a field index
    /// is invalid for the first model.
    pub fn configure_note_creation_with_first_available(
        &self,
        field_mappings: &[FieldIndex],
    ) -> Result<(), DisplayAnkiError> {
        // Step 1: Ensure all Anki data is up-to-date.
        self.update_all_anki_maps()?;

        // Step 2: Get details for the *first* model and check for the *first* deck.
        // This is done in a scoped block to release the read lock quickly.
        let (model_details, model_idx, deck_idx) = {
            let global_opts_guard = self.options.read();
            let global_anki_opts = global_opts_guard.anki().read();

            // Get the model at index 0.
            let (_model_name, details) = global_anki_opts
                .get_selected_model(0)
                .map_err(|_| DisplayAnkiError::NoModelsFound)?;

            // Ensure a deck exists at index 0.
            global_anki_opts
                .get_selected_deck(0)
                .map_err(|_| DisplayAnkiError::NoDecksFound)?;

            (details.clone(), 0, 0)
        };

        // Step 3: Create the persistent, name-based field mappings.
        let persistent_fields =
            AnkiTermFieldType::from_field_indices(field_mappings, &model_details)?;

        // Step 4: Create the final AnkiFields configuration object.
        let mut new_anki_fields_config = AnkiFields::default();
        new_anki_fields_config
            .set_fields(persistent_fields)
            .set_selected_model(model_idx)
            .set_selected_deck(deck_idx);

        // Step 5: Save the configuration to the current profile. This requires a write lock.
        let profile_ptr = self.options.read().get_current_profile()?;
        let mut profile_guard = profile_ptr.write();
        profile_guard
            .anki_options_mut()
            .set_anki_fields(Some(new_anki_fields_config));

        Ok(())
    }

    /// A convenience helper that configures note creation with a common default layout
    /// for the first available model.
    ///
    /// This function assumes a standard vocabulary note layout:
    /// - Field 0: Term
    /// - Field 1: Reading
    /// - Field 2: Definition
    ///   It is the easiest way to get started if the user has a basic note type.
    pub fn configure_note_creation_with_first_available_defaults(
        &self,
    ) -> Result<(), DisplayAnkiError> {
        // A common, sensible default mapping.
        let default_mappings = [
            FieldIndex::Term(0),
            FieldIndex::Reading(1),
            FieldIndex::Definition(2),
        ];
        // Re-use the main helper function.
        self.configure_note_creation_with_first_available(&default_mappings)
    }

    /// Automatically configures note creation with zero user input.
    ///
    /// This is the most abstract helper, designed to "just work" for the most common use cases.
    /// It performs the following actions:
    /// 1. Fetches the latest model and deck information from Anki.
    /// 2. Selects the **first available model** and the **first available deck**.
    /// 3. Intelligently maps standard data fields to the model's fields in a priority order:
    ///    - `Term` -> Field 0
    ///    - `Reading` -> Field 1
    ///    - `Definition` -> Field 2
    ///    - `Sentence` -> Field 3
    ///    - (and so on...)
    /// 4. The mapping automatically stops if the model runs out of fields. For example, a model
    ///    with only 2 fields will be configured for `Term` and `Reading`.
    ///
    /// # Errors
    /// Returns an error if no models or decks are found in the user's Anki collection.
    pub fn configure_note_creation_auto(&self) -> Result<(), DisplayAnkiError> {
        // Step 1: Ensure all Anki data is up-to-date.
        self.update_all_anki_maps()?;

        // Step 2: Get details for the first model and check for the first deck.
        let (model_details, model_idx, deck_idx) = {
            let global_opts_guard = self.options.read();
            let global_anki_opts = global_opts_guard.anki().read();

            // Get the model at index 0.
            let (_model_name, details) = global_anki_opts
                .get_selected_model(0)
                .map_err(|_| DisplayAnkiError::NoModelsFound)?;

            // Ensure a deck exists at index 0.
            global_anki_opts
                .get_selected_deck(0)
                .map_err(|_| DisplayAnkiError::NoDecksFound)?;

            (details.clone(), 0, 0)
        };

        // Step 3: Automatically generate field mappings based on model's available fields.
        let field_mappings = {
            // Define the priority order of how fields should be mapped.
            let desired_field_constructors: &[fn(usize) -> FieldIndex] = &[
                FieldIndex::Term, // Highest priority
                FieldIndex::Reading,
                FieldIndex::Definition,
                FieldIndex::Sentence,
                FieldIndex::Frequency,
                FieldIndex::TermAudio,
                FieldIndex::SentenceAudio,
                FieldIndex::Image,
                FieldIndex::Deinflections, // Lowest priority
            ];

            let num_fields_in_model = model_details.fields.len();
            let mut mappings = Vec::new();

            // Iterate through our desired order and assign to available field indices.
            for (i, constructor) in desired_field_constructors.iter().enumerate() {
                if i < num_fields_in_model {
                    // The model has a field at this index, so create the mapping.
                    mappings.push(constructor(i));
                } else {
                    // We've run out of fields on the model, so stop mapping.
                    break;
                }
            }
            mappings
        };

        // Step 4: Convert to persistent format and save the configuration.
        // This logic is now familiar from the other helpers.
        let persistent_fields =
            AnkiTermFieldType::from_field_indices(&field_mappings, &model_details)?;

        let mut new_anki_fields_config = AnkiFields::default();
        new_anki_fields_config
            .set_fields(persistent_fields)
            .set_selected_model(model_idx)
            .set_selected_deck(deck_idx);

        let profile_ptr = self.options.read().get_current_profile()?;
        let mut profile_guard = profile_ptr.write();
        profile_guard
            .anki_options_mut()
            .set_anki_fields(Some(new_anki_fields_config));

        Ok(())
    }
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn build_sentence_preview(raw: &str, max_chars: usize) -> Option<String> {
    let stripped = strip_html_tags(raw);
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut chars = collapsed.chars();
    let preview: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        Some(format!("{preview}…"))
    } else {
        Some(preview)
    }
}

fn filter_and_sort_note_matches(
    infos: &[anki_direct::result::NotesInfoData],
    query_term: &str,
    term_field_name: &str,
    sentence_field_name: Option<&str>,
) -> Vec<AnkiNoteMatch> {
    let trimmed = query_term.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let lower = trimmed.to_lowercase();

    let mut ranked: Vec<(bool, AnkiNoteMatch)> = Vec::new();
    for info in infos {
        let Some(field) = info.fields.get(term_field_name) else {
            continue;
        };
        let cleaned = strip_html_tags(&field.value).trim().to_string();
        if cleaned.is_empty() {
            continue;
        }
        let exact_case = cleaned == trimmed;
        if !exact_case && cleaned.to_lowercase() != lower {
            continue;
        }
        let sentence_preview = sentence_field_name
            .and_then(|sf| info.fields.get(sf))
            .and_then(|sf| build_sentence_preview(&sf.value, 60));
        ranked.push((
            exact_case,
            AnkiNoteMatch {
                note_id: info.noteId as i64,
                term: cleaned,
                sentence_preview,
            },
        ));
    }

    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.note_id.cmp(&a.1.note_id)));
    ranked.into_iter().map(|(_, m)| m).collect()
}

fn format_headword_terms(entry: &TermDictionaryEntry) -> String {
    let mut seen = HashSet::new();
    entry
        .headwords
        .iter()
        .map(|hw| hw.term.as_str())
        .filter(|term| !term.is_empty() && seen.insert(*term))
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_headword_readings(entry: &TermDictionaryEntry) -> String {
    let mut seen = HashSet::new();
    entry
        .headwords
        .iter()
        .map(|hw| hw.reading.as_str())
        .filter(|reading| !reading.is_empty() && seen.insert(*reading))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Formats all definitions of a [`TermDictionaryEntry`] as HTML or plain text.
pub fn format_definitions(entry: &TermDictionaryEntry, format: DefinitionFormat) -> String {
    format_definitions_with_styles(entry, format, &HashMap::new())
}

/// Formats all definitions of a [`TermDictionaryEntry`] as Yomitan-wrapped HTML (with scoped
/// per-dictionary `<style>` tags from `styles_by_dict`) or as plain text.
pub fn format_definitions_with_styles(
    entry: &TermDictionaryEntry,
    format: DefinitionFormat,
    styles_by_dict: &HashMap<String, String>,
) -> String {
    match format {
        DefinitionFormat::Html => format_glossary_html_with_styles(entry, styles_by_dict),
        DefinitionFormat::PlainText => entry
            .definitions
            .iter()
            .flat_map(|def| def.plain_text_entries())
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// Formats all frequency entries of a [`TermDictionaryEntry`] as HTML or plain text.
pub fn format_frequencies(entry: &TermDictionaryEntry, format: DefinitionFormat) -> String {
    let mut seen = HashSet::new();
    let mut items: Vec<(String, String)> = Vec::new();
    for freq in &entry.frequencies {
        let dict_name = if !freq.dictionary_alias.is_empty() {
            freq.dictionary_alias.as_str()
        } else {
            freq.dictionary.as_str()
        };
        let value = freq
            .display_value
            .clone()
            .unwrap_or_else(|| freq.frequency.to_string());
        let key = (dict_name.to_string(), value);
        if seen.insert(key.clone()) {
            items.push(key);
        }
    }
    if items.is_empty() {
        return String::new();
    }
    match format {
        DefinitionFormat::Html => {
            let list_items: String = items
                .into_iter()
                .map(|(dict, val)| format!("<li>{dict}: {val}</li>"))
                .collect();
            format!("<ul style=\"text-align: left;\">{list_items}</ul>")
        }
        DefinitionFormat::PlainText => items
            .into_iter()
            .map(|(dict, val)| format!("{dict}: {val}"))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn escape_html_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Formats all deduplicated deinflection rule chains of a [`TermDictionaryEntry`] as HTML or plain text.
pub fn format_deinflections(entry: &TermDictionaryEntry, format: DefinitionFormat) -> String {
    let mut seen = HashSet::new();
    let mut chains: Vec<String> = Vec::new();
    for cand in &entry.inflection_rule_chain_candidates {
        if cand.inflection_rules.is_empty() {
            continue;
        }
        let chain = cand
            .inflection_rules
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>()
            .join(" → ");
        if !chain.is_empty() && seen.insert(chain.clone()) {
            chains.push(chain);
        }
    }
    if chains.is_empty() {
        return String::new();
    }
    match format {
        DefinitionFormat::Html => {
            let list_items: String = chains
                .into_iter()
                .map(|chain| format!("<li>{}</li>", escape_html_text(&chain)))
                .collect();
            format!("<ul style=\"text-align: left;\">{list_items}</ul>")
        }
        DefinitionFormat::PlainText => chains.join(", "),
    }
}

fn attach_media(input: &MediaInput, field_name: &str) -> Result<Media, DisplayAnkiError> {
    match input {
        MediaInput::Path(path) => attach_media_file(path, field_name),
        MediaInput::Bytes(media) => attach_media_bytes(media, field_name),
    }
}

fn attach_media_file(path: &Path, field_name: &str) -> Result<Media, DisplayAnkiError> {
    let source = MediaSource::from_path(path)
        .map_err(|e| DisplayAnkiError::Custom(format!("Invalid media path: {e}")))?;
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| DisplayAnkiError::Custom(format!("Invalid media filename: {}", path.display())))?
        .to_string();
    let media = MediaBuilder::default()
        .filename(filename)
        .path(source)
        .fields(vec![field_name.to_string()])
        .build()
        .map_err(|e| DisplayAnkiError::Custom(format!("Failed to build media: {e}")))?;
    Ok(media)
}

fn attach_media_bytes(media: &InMemoryMedia, field_name: &str) -> Result<Media, DisplayAnkiError> {
    if media.filename.trim().is_empty() {
        return Err(DisplayAnkiError::Custom(
            "Invalid in-memory media filename: filename is empty".to_string(),
        ));
    }
    if media.data.is_empty() {
        return Err(DisplayAnkiError::Custom(format!(
            "Invalid in-memory media '{}': data is empty",
            media.filename
        )));
    }
    MediaBuilder::default()
        .filename(media.filename.clone())
        .path(MediaSource::Data(media.data.clone()))
        .fields(vec![field_name.to_string()])
        .build()
        .map_err(|e| DisplayAnkiError::Custom(format!("Failed to build media: {e}")))
}

#[cfg(test)]
#[cfg(feature = "anki")]
mod displayanki {
    use crate::anki::core::DisplayAnki;
    use crate::settings::core::{FieldIndex, YomichanOptions};
    use crate::utils::test_utils::{TEST_PATHS, YCD};
    use crate::{Ptr, Yomichan};
    use parking_lot::Mutex;
    use scopeguard;
    use std::sync::{Arc, LazyLock};

    static DISPLAYANKI: LazyLock<Mutex<DisplayAnki>> = LazyLock::new(|| {
        let options = Ptr::new(YomichanOptions::new());
        Mutex::new(DisplayAnki::default_latest(options))
    });

    #[ignore]
    #[test]
    fn test_cache_persisting() {
        {
            let ycd = Yomichan::new(&TEST_PATHS.tests_yomichan_db_path).unwrap();
            let displayanki = ycd.anki();
            {
                displayanki.update_all_anki_maps().unwrap();
                let opts = ycd.options().read_arc();
                let global_anki = opts.anki().read();
                let map = global_anki.note_models_map();
                assert!(!map.is_empty());
                // if you dbg map here it works
            }
            ycd.save_settings().unwrap();
        }
        // this dbg is empty
        {
            let ycd = Yomichan::new(&TEST_PATHS.tests_yomichan_db_path).unwrap();
            let opts = ycd.options().read_arc();
            let global_anki = opts.anki().read();
            let map = global_anki.note_models_map();
            dbg!(map);
        }
    }

    #[ignore]
    #[test]
    fn update_all_anki_maps() {
        let anki = DISPLAYANKI.lock();
        anki.update_all_anki_maps().unwrap();
        let opts = anki.options().read();
        let anki = opts.anki().read();
        let map = anki.note_models_map();
        dbg!(map);
    }

    #[test]
    fn test_build_note_html_plain_media_and_persistence() {
        use super::*;
        use crate::models::dictionary::{
            TermDefinition, TermDictionaryEntry, TermFrequency, TermHeadword,
        };
        use anki_direct::model::{FullModelDetails, ModelStyling, ModelTemplates};
        use indexmap::IndexMap;
        use yomichan_importer::dictionary_database::TermSourceMatchSource;
        use yomichan_importer::structured_content::TermGlossaryContentGroup;

        let base = std::env::temp_dir().join(format!("yomichan_anki_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("anki_test.ycd");
        let audio_path = base.join("clip.mp3");
        let img_path = base.join("frame.jpg");
        let notes_json_path = base.join("notes.json");
        std::fs::write(&audio_path, b"FAKE_MP3_BYTES").unwrap();
        std::fs::write(&img_path, b"FAKE_JPG_BYTES").unwrap();

        {
            let ycd = Yomichan::new(&db_path).unwrap();
            {
                let opts_ptr = ycd.options();
                let opts = opts_ptr.read();
                let mut global_anki = opts.anki().write();
                let mut models = IndexMap::new();
                models.insert(
                    "aramrw".to_string(),
                    FullModelDetails {
                        name: "aramrw".to_string(),
                        fields: vec![
                            "wordDictionaryForm".to_string(),
                            "sentence".to_string(),
                            "definition".to_string(),
                            "wordAudio".to_string(),
                            "picture".to_string(),
                            "frequency".to_string(),
                        ],
                        templates: ModelTemplates {
                            inner: IndexMap::new(),
                        },
                        styling: ModelStyling {
                            css: String::new(),
                            is_cloze: false,
                        },
                    },
                );
                *global_anki.note_models_map_mut() = models.into();
                let mut decks = IndexMap::new();
                decks.insert("deutch".to_string(), None);
                *global_anki.decks_map_mut() = decks.into();
            }

            ycd.anki()
                .configure_note_creation_by_names(
                    "aramrw",
                    "deutch",
                    &[
                        AnkiTermFieldType::Term("wordDictionaryForm".to_string()),
                        AnkiTermFieldType::Sentence("sentence".to_string()),
                        AnkiTermFieldType::Definition("definition".to_string()),
                        AnkiTermFieldType::TermAudio("wordAudio".to_string()),
                        AnkiTermFieldType::Image("picture".to_string()),
                        AnkiTermFieldType::Frequency("frequency".to_string()),
                    ],
                    false,
                )
                .unwrap();
            ycd.anki().set_tags(vec!["yomichan".to_string()]).unwrap();
            ycd.save_settings().unwrap();
        }

        // Reopen from disk to verify settings + Anki mapping persistence
        let ycd = Yomichan::new(&db_path).unwrap();
        let entry = TermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary: true,
            text_processor_rule_chain_candidates: vec![],
            inflection_rule_chain_candidates: vec![],
            score: 0,
            frequency_order: 0,
            dictionary_alias: "wty-de-en".to_string(),
            dictionary_index: 0,
            source_term_exact_match_count: 1,
            match_primary_reading: false,
            max_original_text_length: 8,
            headwords: vec![TermHeadword {
                index: 0,
                term: "aufspüren".to_string(),
                reading: String::new(),
                sources: vec![],
                tags: vec![],
                word_classes: vec!["verb".to_string()],
            }],
            definitions: vec![TermDefinition {
                id: "d1".to_string(),
                index: 0,
                headword_indices: vec![0],
                dictionary: "wty-de-en".to_string(),
                dictionary_index: 0,
                dictionary_alias: "wty-de-en".to_string(),
                score: 0,
                frequency_order: 0,
                sequences: vec![],
                is_primary: true,
                tags: vec![],
                entries: vec![TermGlossaryContentGroup {
                    html: "<ol><li>to track down, trace</li></ol>".into(),
                }],
            }],
            pronunciations: vec![],
            frequencies: vec![TermFrequency {
                index: 0,
                headword_index: 0,
                dictionary: "yzk-freq-de-v3".to_string(),
                dictionary_index: 1,
                dictionary_alias: "yzk-freq-de-v3".to_string(),
                has_reading: false,
                frequency: 4200,
                display_value: Some("4200".to_string()),
                display_value_parsed: true,
            }],
        };

        let html_note = ycd
            .anki()
            .build_note(
                &entry,
                &NoteBuildOptions {
                    sentence: Some("Ich konnte ihn nicht <span class=\"highlight\">aufspüren</span>.".to_string()),
                    definition_format: DefinitionFormat::Html,
                    term_audio: Some(MediaInput::Path(audio_path.clone())),
                    image: Some(MediaInput::Path(img_path.clone())),
                    extra_tags: vec!["sao".to_string()],
                    ..Default::default()
                },
            )
            .unwrap();

        let html_json = serde_json::to_value(&html_note).unwrap();
        assert_eq!(html_json["deckName"], "deutch");
        assert_eq!(html_json["modelName"], "aramrw");
        assert_eq!(html_json["fields"]["wordDictionaryForm"], "aufspüren");
        assert_eq!(
            html_json["fields"]["definition"],
            "<div style=\"text-align: left;\" class=\"yomitan-glossary\"><div data-dictionary=\"wty-de-en\"><span><ol><li>to track down, trace</li></ol></span></div></div>"
        );
        assert_eq!(
            html_json["fields"]["frequency"],
            "<ul style=\"text-align: left;\"><li>yzk-freq-de-v3: 4200</li></ul>"
        );
        assert!(html_json["audio"][0].get("path").is_none());
        assert!(html_json["audio"][0].get("url").is_none());
        assert!(html_json["audio"][0]["data"].as_str().is_some());
        assert!(html_json["picture"][0].get("path").is_none());
        assert!(html_json["picture"][0]["data"].as_str().is_some());

        let plain_note = ycd
            .anki()
            .build_note(
                &entry,
                &NoteBuildOptions {
                    sentence: Some("Ich konnte ihn nicht aufspüren.".to_string()),
                    definition_format: DefinitionFormat::PlainText,
                    ..Default::default()
                },
            )
            .unwrap();
        let plain_json = serde_json::to_value(&plain_note).unwrap();
        assert_eq!(plain_json["fields"]["definition"], "- to track down, trace");
        assert_eq!(plain_json["fields"]["frequency"], "yzk-freq-de-v3: 4200");

        DisplayAnki::save_notes(&notes_json_path, &[html_note, plain_note]).unwrap();
        let loaded = DisplayAnki::load_notes(&notes_json_path).unwrap();
        assert_eq!(loaded.len(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn updated_anki_maps_preserve_each_profiles_deck_and_model_when_reordered() {
        use crate::anki::core::apply_updated_anki_maps;
        use crate::settings::core::AnkiFields;
        use anki_direct::model::{FullModelDetails, ModelStyling, ModelTemplates};
        use indexmap::IndexMap;

        let make_model = |name: &str, field: &str| FullModelDetails {
            name: name.to_string(),
            fields: vec![field.to_string()],
            templates: ModelTemplates {
                inner: IndexMap::new(),
            },
            styling: ModelStyling {
                css: String::new(),
                is_cloze: false,
            },
        };

        let mut opts = YomichanOptions::new();

        let mut initial_decks = IndexMap::new();
        initial_decks.insert("GermanDeck".to_string(), None);
        initial_decks.insert("SpanishDeck".to_string(), None);

        let mut initial_models = IndexMap::new();
        initial_models.insert(
            "GermanNote".to_string(),
            make_model("GermanNote", "Word"),
        );
        initial_models.insert(
            "SpanishNote".to_string(),
            make_model("SpanishNote", "Palabra"),
        );

        apply_updated_anki_maps(&mut opts, initial_models.into(), initial_decks.into());

        // Select deck 0 / model 0 in Default, then create an independent Spanish profile
        {
            let def_pf = opts.get_current_profile().unwrap();
            let mut def = def_pf.write();
            let mut fields = AnkiFields::default();
            fields.set_selected_deck(0);
            fields.set_selected_model(0);
            def.anki_options_mut().set_anki_fields(Some(fields));
        }

        opts.create_new_profile("Spanish").unwrap();
        {
            let es_pf = opts.find_profile_by_name("Spanish").unwrap();
            let mut es = es_pf.write();
            let mut fields = AnkiFields::default();
            fields.set_selected_deck(1);
            fields.set_selected_model(1);
            es.anki_options_mut().set_anki_fields(Some(fields));
        }

        // Verify Default was NOT mutated by Spanish!
        assert_eq!(
            *opts
                .find_profile_by_name("Default")
                .unwrap()
                .read()
                .anki_options()
                .anki_fields()
                .as_ref()
                .unwrap()
                .selected_deck(),
            0
        );

        // Now refresh Anki maps with reversed order + an extra deck at the front
        let mut reordered_decks = IndexMap::new();
        reordered_decks.insert("AlphaDeck".to_string(), None);
        reordered_decks.insert("SpanishDeck".to_string(), None);
        reordered_decks.insert("GermanDeck".to_string(), None);

        let mut reordered_models = IndexMap::new();
        reordered_models.insert(
            "SpanishNote".to_string(),
            make_model("SpanishNote", "Palabra"),
        );
        reordered_models.insert(
            "GermanNote".to_string(),
            make_model("GermanNote", "Word"),
        );

        apply_updated_anki_maps(&mut opts, reordered_models.into(), reordered_decks.into());

        let def_pf = opts.find_profile_by_name("Default").unwrap();
        let def_guard = def_pf.read();
        let def_fields = def_guard.anki_options().anki_fields().as_ref().unwrap();
        assert_eq!(*def_fields.selected_deck(), 2); // GermanDeck moved 0 -> 2
        assert_eq!(*def_fields.selected_model(), 1); // GermanNote moved 0 -> 1

        let es_pf = opts.find_profile_by_name("Spanish").unwrap();
        let es_guard = es_pf.read();
        let es_fields = es_guard.anki_options().anki_fields().as_ref().unwrap();
        assert_eq!(*es_fields.selected_deck(), 1); // SpanishDeck stayed at 1
        assert_eq!(*es_fields.selected_model(), 0); // SpanishNote moved 1 -> 0
    }

    #[test]
    fn build_note_attaches_in_memory_media_without_disk_reads() {
        use super::*;
        use crate::models::dictionary::{TermDictionaryEntry, TermHeadword};
        use anki_direct::model::{FullModelDetails, ModelStyling, ModelTemplates};
        use indexmap::IndexMap;
        use yomichan_importer::dictionary_database::TermSourceMatchSource;

        let base = std::env::temp_dir().join(format!("yomichan_anki_mem_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("anki_mem_test.ycd");
        let ycd = Yomichan::new(&db_path).unwrap();

        {
            let opts_ptr = ycd.options();
            let opts = opts_ptr.read();
            let mut global_anki = opts.anki().write();
            let mut models = IndexMap::new();
            models.insert(
                "mem_model".to_string(),
                FullModelDetails {
                    name: "mem_model".to_string(),
                    fields: vec![
                        "Word".to_string(),
                        "TermAudio".to_string(),
                        "SentenceAudio".to_string(),
                        "Picture".to_string(),
                    ],
                    templates: ModelTemplates {
                        inner: IndexMap::new(),
                    },
                    styling: ModelStyling {
                        css: String::new(),
                        is_cloze: false,
                    },
                },
            );
            *global_anki.note_models_map_mut() = models.into();
            let mut decks = IndexMap::new();
            decks.insert("Default".to_string(), None);
            *global_anki.decks_map_mut() = decks.into();
        }

        ycd.anki()
            .configure_note_creation_by_names(
                "mem_model",
                "Default",
                &[
                    AnkiTermFieldType::Term("Word".to_string()),
                    AnkiTermFieldType::TermAudio("TermAudio".to_string()),
                    AnkiTermFieldType::SentenceAudio("SentenceAudio".to_string()),
                    AnkiTermFieldType::Image("Picture".to_string()),
                ],
                false,
            )
            .unwrap();

        let entry = TermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary: true,
            text_processor_rule_chain_candidates: vec![],
            inflection_rule_chain_candidates: vec![],
            score: 0,
            frequency_order: 0,
            dictionary_alias: String::new(),
            dictionary_index: 0,
            source_term_exact_match_count: 1,
            match_primary_reading: false,
            max_original_text_length: 8,
            headwords: vec![TermHeadword {
                index: 0,
                term: "paradero".to_string(),
                reading: String::new(),
                sources: vec![],
                tags: vec![],
                word_classes: vec![],
            }],
            definitions: vec![],
            pronunciations: vec![],
            frequencies: vec![],
        };

        let audio_bytes = b"INMEM_MP3_DATA".to_vec();
        let image_bytes = b"INMEM_WEBP_DATA".to_vec();

        let note = ycd
            .anki()
            .build_note(
                &entry,
                &NoteBuildOptions {
                    term_audio: Some(MediaInput::from_bytes(
                        "term_123.mp3",
                        b"INMEM_TERM_MP3".to_vec(),
                    )),
                    sentence_audio: Some(MediaInput::Bytes(InMemoryMedia {
                        filename: "clip_123.mp3".to_string(),
                        data: audio_bytes.clone(),
                    })),
                    image: Some(MediaInput::Bytes(InMemoryMedia {
                        filename: "clip_123.webp".to_string(),
                        data: image_bytes.clone(),
                    })),
                    ..Default::default()
                },
            )
            .unwrap();

        let note_json = serde_json::to_value(&note).unwrap();
        assert_eq!(note_json["audio"][0]["filename"], "term_123.mp3");
        assert!(note_json["audio"][0].get("path").is_none());
        assert_eq!(
            note_json["audio"][0]["data"].as_str(),
            Some("SU5NRU1fVEVSTV9NUDM=")
        );
        assert_eq!(note_json["audio"][1]["filename"], "clip_123.mp3");
        assert!(note_json["audio"][1].get("path").is_none());
        assert!(note_json["audio"][1].get("url").is_none());
        assert_eq!(
            note_json["audio"][1]["data"].as_str(),
            Some("SU5NRU1fTVAzX0RBVEE=")
        );
        assert_eq!(note_json["picture"][0]["filename"], "clip_123.webp");
        assert!(note_json["picture"][0].get("path").is_none());
        assert!(note_json["picture"][0].get("url").is_none());
        assert_eq!(
            note_json["picture"][0]["data"].as_str(),
            Some("SU5NRU1fV0VCUF9EQVRB")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn build_update_note_payload_serializes_fields_base64_media_and_tags() {
        use super::*;
        use anki_direct::model::{FullModelDetails, ModelStyling, ModelTemplates};
        use indexmap::IndexMap;

        let base = std::env::temp_dir().join(format!("yomichan_anki_upd_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("anki_upd_test.ycd");
        let ycd = Yomichan::new(&db_path).unwrap();

        {
            let opts_ptr = ycd.options();
            let opts = opts_ptr.read();
            let mut global_anki = opts.anki().write();
            let mut models = IndexMap::new();
            models.insert(
                "upd_model".to_string(),
                FullModelDetails {
                    name: "upd_model".to_string(),
                    fields: vec![
                        "Word".to_string(),
                        "Sentence".to_string(),
                        "SentenceAudio".to_string(),
                        "Picture".to_string(),
                    ],
                    templates: ModelTemplates {
                        inner: IndexMap::new(),
                    },
                    styling: ModelStyling {
                        css: String::new(),
                        is_cloze: false,
                    },
                },
            );
            *global_anki.note_models_map_mut() = models.into();
            let mut decks = IndexMap::new();
            decks.insert("Default".to_string(), None);
            *global_anki.decks_map_mut() = decks.into();
        }

        ycd.anki()
            .configure_note_creation_by_names(
                "upd_model",
                "Default",
                &[
                    AnkiTermFieldType::Term("Word".to_string()),
                    AnkiTermFieldType::Sentence("Sentence".to_string()),
                    AnkiTermFieldType::SentenceAudio("SentenceAudio".to_string()),
                    AnkiTermFieldType::Image("Picture".to_string()),
                ],
                false,
            )
            .unwrap();

        let audio_file = base.join("clip_upd.mp3");
        std::fs::write(&audio_file, b"INMEM_MP3_DATA").unwrap();

        let (note_payload, clean_tags) = ycd
            .anki()
            .build_update_note_payload(
                1700000000123,
                &NoteUpdateOptions {
                    sentence: Some("  Nueva frase  ".to_string()),
                    sentence_audio: Some(MediaInput::Path(audio_file)),
                    image: Some(MediaInput::Bytes(InMemoryMedia {
                        filename: "clip_upd.webp".to_string(),
                        data: b"INMEM_WEBP_DATA".to_vec(),
                    })),
                    extra_tags: vec![
                        "mpv".to_string(),
                        "show ep 1".to_string(),
                        "mpv".to_string(),
                    ],
                    ..Default::default()
                },
            )
            .unwrap();

        let payload = note_payload.expect("expected updateNoteFields payload");
        assert_eq!(payload["note"]["id"], 1700000000123_i64);
        assert_eq!(payload["note"]["fields"]["Sentence"], "Nueva frase");
        assert_eq!(payload["note"]["fields"]["SentenceAudio"], "");
        assert_eq!(payload["note"]["fields"]["Picture"], "");
        assert_eq!(payload["note"]["audio"][0]["filename"], "clip_upd.mp3");
        assert!(payload["note"]["audio"][0].get("path").is_none());
        assert_eq!(
            payload["note"]["audio"][0]["data"].as_str(),
            Some("SU5NRU1fTVAzX0RBVEE=")
        );
        assert_eq!(payload["note"]["picture"][0]["filename"], "clip_upd.webp");
        assert!(payload["note"]["picture"][0].get("path").is_none());
        assert_eq!(
            payload["note"]["picture"][0]["data"].as_str(),
            Some("SU5NRU1fV0VCUF9EQVRB")
        );
        assert_eq!(clean_tags, vec!["mpv", "show_ep_1"]);

        let _ = std::fs::remove_dir_all(&base);
    }

    // #[ignore]
    // #[test]
    // fn build_note() {
    //     let ycd = &YCD;
    //     ycd.set_language("ja").unwrap();
    //     {
    //         let anki = ycd.display_anki();
    //         anki.read().update_all_anki_maps().unwrap();
    //         let anki = anki.read_arc();
    //         let global_opts = anki.options().read_arc();
    //
    //         // check current models to update if some changed for this test
    //         {
    //             dbg!(global_opts.anki().read().decks_map());
    //         };
    //
    //         let global_anki_opts = global_opts.anki().read();
    //         // should be 'aramrw'
    //         let current_model = global_anki_opts.get_selected_model(0).unwrap();
    //         let current_profile = global_opts.get_current_profile().unwrap();
    //         let mut current_profile = current_profile.write();
    //         let anki_opts: &mut AnkiOptions = current_profile.anki_options_mut();
    //         let fields = anki_opts.anki_fields();
    //         let fields: AnkiFields = match fields {
    //             Some(f) => f.clone(),
    //             // need to tell yomichan where to put what
    //             // entry information in the note type fields
    //             None => {
    //                 let intents = [
    //                     FieldIndex::Term(0),
    //                     FieldIndex::Reading(2),
    //                     FieldIndex::Definition(3),
    //                 ];
    //                 let fields =
    //                     AnkiTermFieldType::from_field_indices(&intents, current_model.1).unwrap();
    //                 let mut new = AnkiFields::default();
    //                 new.set_fields(fields)
    //                     .set_selected_model(0)
    //                     .set_selected_deck(0);
    //                 new
    //             }
    //         };
    //         anki_opts.set_anki_fields(Some(fields));
    //     }
    //     let sentence = "日本語が好きです";
    //     let res = ycd.search(sentence).unwrap();
    //     let mut notes = vec![];
    //     let display_anki = ycd.anki();
    //     for item in res {
    //         let entry: Arc<crate::TermSearchResults> = item.results.unwrap();
    //         let first = &entry.dictionary_entries[0];
    //         let note = display_anki
    //             .build_note_from_entry(first, Some(sentence))
    //             .unwrap();
    //         notes.push(note);
    //     }
    //     dbg!(&notes);
    //     let id = display_anki
    //         .client()
    //         .read()
    //         .notes()
    //         .add_notes(&[notes[0].clone()])
    //         .unwrap();
    //     display_anki..notes().gui_edit(id[0]).unwrap();
    // }

    // #[ignore]
    // #[test]
    // fn auto_note() {
    //     let ycd = &YCD;
    //     ycd.set_language("ja").unwrap();
    //
    //     ycd.anki()
    //         .configure_note_creation_with_first_available(&[
    //             FieldIndex::Term(0),
    //             FieldIndex::Sentence(1),
    //             FieldIndex::Definition(3),
    //             FieldIndex::Reading(2),
    //         ])
    //         .unwrap();
    //
    //     // The rest of the test logic remains the same.
    //     let sentence = "日本語が好きです";
    //     let res = ycd.search(sentence).unwrap();
    //     let mut notes = vec![];
    //     let display_anki = ycd.anki();
    //     for item in res {
    //         let entry: Arc<crate::TermSearchResults> = item.results.unwrap();
    //         let first = &entry.dictionary_entries[0];
    //         let note = display_anki
    //             .build_note_from_entry(first, Some(sentence))
    //             .unwrap();
    //         notes.push(note);
    //     }
    //     dbg!(&notes);
    //     let id = display_anki
    //         .client()
    //         .read_arc()
    //         .notes()
    //         .add_notes(&[notes[0].clone()])
    //         .unwrap();
    //     display_anki
    //         .client()
    //         .read_arc()
    //         .notes()
    //         .gui_edit(id[0])
    //         .unwrap();
    // }

    // #[ignore]
    // #[test]
    // fn build_note_auto_config() {
    //     let ycd = &YCD;
    //     ycd.set_language("ja").unwrap();
    //
    //     let display_anki = ycd.anki();
    //     display_anki.configure_note_creation_auto().unwrap();
    //
    //     // The rest of the test logic is identical.
    //     let sentence = format!(
    //         "日本語が好きです - {}",
    //         chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    //     );
    //     let res = ycd.search(sentence.as_str()).unwrap();
    //     let display_anki = ycd.anki();
    //     let entry: Arc<crate::TermSearchResults> = res.into_iter().next().unwrap().results.unwrap();
    //     let first = &entry.dictionary_entries[0];
    //     let note = display_anki
    //         .build_note_from_entry(first, Some(sentence.as_str()))
    //         .unwrap();
    //     dbg!(&note);
    //     let id = display_anki
    //         .client()
    //         .read_arc()
    //         .notes()
    //         .add_notes(&[note])
    //         .unwrap();
    //
    //     display_anki
    //         .client()
    //         .read_arc()
    //         .notes()
    //         .gui_edit(id[0])
    //         .unwrap();
    //
    //     // Use scopeguard to ensure the note is deleted after the test, even if it panics.
    //     let client = display_anki.client().clone();
    //     scopeguard::defer! {
    //         client.read_arc().notes().delete_notes_by_ids(&id).unwrap();
    //     }
    // }

    // #[ignore]
    // #[test]
    // fn streamlined_anki_api_test() {
    //     let ycd = &YCD;
    //     ycd.set_language("es").unwrap();
    //
    //     // 1. Sync Anki data (One-time hydration)
    //     ycd.anki().update_all_anki_maps().unwrap();
    //
    //     // 2. Discover (Populate GUI dropdowns)
    //     let decks = ycd.anki().deck_names();
    //     let models = ycd.anki().model_names();
    //
    //     println!("Available Decks: {:?}", decks);
    //     println!("Available Models: {:?}", models);
    //
    //     if models.is_empty() {
    //         return; // Skip if no models available in local Anki
    //     }
    //
    //     // 3. Configure (The "Hooking Up" part via indices)
    //     // Let's assume the user selects index 0 for both
    //     ycd.anki().select_deck(0).unwrap();
    //     ycd.anki().select_model(0).unwrap();
    //
    //     // Map fields by index (GUI friendly)
    //     ycd.anki()
    //         .set_field_mappings(&[
    //             FieldIndex::Term(0),
    //             FieldIndex::Reading(2),
    //             FieldIndex::Definition(3),
    //         ])
    //         .unwrap();
    //
    //     // 4. Action (The "Star" button)
    //     let sentence = "espanol es muy bueno";
    //     let res = ycd.search(sentence).unwrap();
    //     let first_segment = res.into_iter().find(|s| s.results.is_some()).unwrap();
    //     let results = first_segment.results.unwrap();
    //     let first_entry = &results.dictionary_entries[0];
    //
    //     // This one call builds and adds the note
    //     let note_ids = ycd.anki().add_entry(first_entry, Some(sentence)).unwrap();
    //     println!("Added note IDs: {:?}", note_ids);
    //
    //     // 5. Cleanup
    //     let client = ycd.anki().client().clone();
    //     client
    //         .read_arc()
    //         .notes()
    //         .delete_notes_by_ids(&note_ids)
    //         .unwrap();
    // }
}

#[cfg(test)]
mod tests {
    use anki_direct::model::{FullModelDetails, ModelStyling, ModelTemplates};
    use anki_direct::result::{FieldData, NotesInfoData};
    use indexmap::IndexMap;
    use yomichan_importer::dictionary_database::TermSourceMatchSource;
    use yomichan_importer::structured_content::TermGlossaryContentGroup;

    use super::{
        AnkiNoteMatch, DefinitionFormat, InMemoryMedia, MediaInput, NoteBuildOptions,
        NoteModTimeEntry, filter_and_sort_note_matches, pick_latest_modified_note_id,
    };
    use crate::models::dictionary::{
        TermDefinition, TermDictionaryEntry, TermFrequency, TermHeadword,
    };
    use crate::settings::core::FieldIndex;
    use crate::Yomichan;

    #[test]
    fn pick_latest_modified_note_id_prefers_most_recently_modified() {
        let entries = vec![
            NoteModTimeEntry {
                note_id: 200,
                mod_time: 1_000,
            },
            NoteModTimeEntry {
                note_id: 100,
                mod_time: 1_500,
            },
        ];
        assert_eq!(pick_latest_modified_note_id(&entries, &[100, 200]), Some(100));

        let tied = vec![
            NoteModTimeEntry {
                note_id: 150,
                mod_time: 2_000,
            },
            NoteModTimeEntry {
                note_id: 250,
                mod_time: 2_000,
            },
        ];
        assert_eq!(pick_latest_modified_note_id(&tied, &[150, 250]), Some(250));

        assert_eq!(pick_latest_modified_note_id(&[], &[50, 120]), Some(120));
        assert_eq!(pick_latest_modified_note_id(&[], &[]), None);
    }

    #[test]
    fn filter_and_sort_note_matches_ranks_exact_case_and_newest_first() {
        let make_info = |id: u128, term: &str, sentence: &str| {
            let mut fields = IndexMap::new();
            fields.insert(
                "Expression".to_string(),
                FieldData {
                    value: term.to_string(),
                    order: 0,
                },
            );
            fields.insert(
                "Sentence".to_string(),
                FieldData {
                    value: sentence.to_string(),
                    order: 1,
                },
            );
            NotesInfoData {
                noteId: id,
                modelName: "Default".to_string(),
                tags: Vec::new(),
                fields,
            }
        };

        let infos = vec![
            make_info(10, "<span>casa</span>", "En la   <b>casa</b>"),
            make_info(30, "casas", "Muchas casas"),
            make_info(20, "Casa", "Una casa"),
            make_info(25, "casa", "Otra casa"),
        ];

        let matches = filter_and_sort_note_matches(&infos, "Casa", "Expression", Some("Sentence"));
        assert_eq!(
            matches,
            vec![
                AnkiNoteMatch {
                    note_id: 20,
                    term: "Casa".to_string(),
                    sentence_preview: Some("Una casa".to_string()),
                },
                AnkiNoteMatch {
                    note_id: 25,
                    term: "casa".to_string(),
                    sentence_preview: Some("Otra casa".to_string()),
                },
                AnkiNoteMatch {
                    note_id: 10,
                    term: "casa".to_string(),
                    sentence_preview: Some("En la casa".to_string()),
                },
            ]
        );
    }

    #[test]
    fn build_overwrite_note_payload_omits_term_and_rewrites_other_fields() {
        let base = std::env::temp_dir().join(format!("yomichan_overwrite_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("overwrite_test.ycd");
        let ycd = Yomichan::new(&db_path).unwrap();

        {
            let opts_ptr = ycd.options();
            let opts = opts_ptr.read();
            let mut global_anki = opts.anki().write();
            let mut models = IndexMap::new();
            models.insert(
                "Basic".to_string(),
                FullModelDetails {
                    name: "Basic".to_string(),
                    fields: vec![
                        "Expression".to_string(),
                        "Reading".to_string(),
                        "Sentence".to_string(),
                        "Glossary".to_string(),
                        "Frequency".to_string(),
                        "TermAudio".to_string(),
                        "SentenceAudio".to_string(),
                        "Image".to_string(),
                    ],
                    styling: ModelStyling {
                        css: String::new(),
                        is_cloze: false,
                    },
                    templates: ModelTemplates {
                        inner: IndexMap::new(),
                    },
                },
            );
            *global_anki.note_models_map_mut() = models.into();
            let mut decks = IndexMap::new();
            decks.insert("Default".to_string(), None);
            *global_anki.decks_map_mut() = decks.into();
        }

        let anki = ycd.anki();
        anki.select_deck(0).unwrap();
        anki.select_model(0).unwrap();
        anki.set_field_mappings(&[
            FieldIndex::Term(0),
            FieldIndex::Reading(1),
            FieldIndex::Sentence(2),
            FieldIndex::Definition(3),
            FieldIndex::Frequency(4),
            FieldIndex::TermAudio(5),
            FieldIndex::SentenceAudio(6),
            FieldIndex::Image(7),
        ])
        .unwrap();
        anki.set_tags(vec!["yomichan".to_string()]).unwrap();

        let entry = TermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary: true,
            text_processor_rule_chain_candidates: Vec::new(),
            inflection_rule_chain_candidates: Vec::new(),
            score: 0,
            frequency_order: 0,
            dictionary_alias: String::new(),
            dictionary_index: 0,
            source_term_exact_match_count: 1,
            match_primary_reading: true,
            max_original_text_length: 2,
            headwords: vec![TermHeadword {
                index: 0,
                term: "食べる".to_string(),
                reading: "たべる".to_string(),
                sources: Vec::new(),
                tags: Vec::new(),
                word_classes: Vec::new(),
            }],
            definitions: vec![TermDefinition {
                id: "d1".to_string(),
                index: 0,
                headword_indices: vec![0],
                dictionary: "JMdict".to_string(),
                dictionary_alias: "JMdict".to_string(),
                dictionary_index: 0,
                score: 0,
                frequency_order: 0,
                sequences: Vec::new(),
                tags: Vec::new(),
                entries: vec![TermGlossaryContentGroup {
                    html: "to eat".into(),
                }],
                is_primary: true,
            }],
            pronunciations: Vec::new(),
            frequencies: vec![TermFrequency {
                index: 0,
                dictionary: "JPDB".to_string(),
                dictionary_alias: "JPDB".to_string(),
                dictionary_index: 0,
                headword_index: 0,
                frequency: 120,
                display_value: Some("120".to_string()),
                display_value_parsed: true,
                has_reading: true,
            }],
        };

        let opts = NoteBuildOptions {
            sentence: Some("ラーメンを食べる。".to_string()),
            definition_format: DefinitionFormat::PlainText,
            image: Some(MediaInput::Bytes(InMemoryMedia {
                filename: "clip.jpg".to_string(),
                data: vec![1, 2, 3],
            })),
            extra_tags: vec!["mpv".to_string(), "ep 1".to_string()],
            ..Default::default()
        };

        let (payload, tags) = anki
            .build_overwrite_note_payload(42, &entry, &opts)
            .expect("build overwrite payload");
        let note = payload.expect("note payload")["note"].clone();
        let fields = note["fields"].as_object().expect("fields object");

        assert!(
            !fields.contains_key("Expression"),
            "Term field must not be overwritten"
        );
        assert_eq!(fields["Reading"], "たべる");
        assert_eq!(fields["Sentence"], "ラーメンを食べる。");
        assert_eq!(fields["Glossary"], "to eat");
        assert_eq!(fields["Frequency"], "JPDB: 120");
        assert_eq!(fields["TermAudio"], "");
        assert_eq!(fields["SentenceAudio"], "");
        assert_eq!(fields["Image"], "");
        assert_eq!(note["picture"].as_array().unwrap().len(), 1);
        assert!(note.get("audio").is_none());
        assert_eq!(tags, vec!["yomichan", "mpv", "ep_1"]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn format_deinflections_formats_dedups_and_escapes() {
        use super::*;
        use crate::models::dictionary::{TermDictionaryEntry, TermHeadword};
        use deinflector::transformer::{
            InflectionRule, InflectionRuleChainCandidate, InflectionSource,
        };
        use yomichan_importer::dictionary_database::TermSourceMatchSource;

        let make_rule = |name: &str| InflectionRule {
            name: name.to_string(),
            description: None,
        };

        let mut entry = TermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary: true,
            text_processor_rule_chain_candidates: Vec::new(),
            inflection_rule_chain_candidates: Vec::new(),
            score: 0,
            frequency_order: 0,
            dictionary_alias: String::new(),
            dictionary_index: 0,
            source_term_exact_match_count: 1,
            match_primary_reading: false,
            max_original_text_length: 4,
            headwords: vec![TermHeadword {
                index: 0,
                term: "verängstigen".to_string(),
                reading: String::new(),
                sources: Vec::new(),
                tags: Vec::new(),
                word_classes: Vec::new(),
            }],
            definitions: Vec::new(),
            pronunciations: Vec::new(),
            frequencies: Vec::new(),
        };

        assert_eq!(format_deinflections(&entry, DefinitionFormat::Html), "");
        assert_eq!(format_deinflections(&entry, DefinitionFormat::PlainText), "");

        entry.inflection_rule_chain_candidates = vec![
            InflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: Vec::new(),
            },
            InflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: vec![make_rule("past participle")],
            },
            InflectionRuleChainCandidate {
                source: InflectionSource::Dictionary,
                inflection_rules: vec![make_rule("past participle")],
            },
            InflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: vec![make_rule("polite"), make_rule("past <test> & more")],
            },
        ];

        assert_eq!(
            format_deinflections(&entry, DefinitionFormat::Html),
            "<ul style=\"text-align: left;\"><li>past participle</li><li>polite → past &lt;test&gt; &amp; more</li></ul>"
        );
        assert_eq!(
            format_deinflections(&entry, DefinitionFormat::PlainText),
            "past participle, polite → past <test> & more"
        );
    }

    #[test]
    fn build_note_and_overwrite_populate_deinflections_field() {
        use super::*;
        use crate::models::dictionary::{TermDictionaryEntry, TermHeadword};
        use anki_direct::model::{FullModelDetails, ModelStyling, ModelTemplates};
        use deinflector::transformer::{
            InflectionRule, InflectionRuleChainCandidate, InflectionSource,
        };
        use indexmap::IndexMap;
        use yomichan_importer::dictionary_database::TermSourceMatchSource;

        let base = std::env::temp_dir().join(format!("yomichan_deinf_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("deinf_test.ycd");
        let ycd = Yomichan::new(&db_path).unwrap();

        {
            let opts_ptr = ycd.options();
            let opts = opts_ptr.read();
            let mut global_anki = opts.anki().write();
            let mut models = IndexMap::new();
            models.insert(
                "aramrw".to_string(),
                FullModelDetails {
                    name: "aramrw".to_string(),
                    fields: vec![
                        "wordDictionaryForm".to_string(),
                        "sentence".to_string(),
                        "deinflections".to_string(),
                    ],
                    templates: ModelTemplates {
                        inner: IndexMap::new(),
                    },
                    styling: ModelStyling {
                        css: String::new(),
                        is_cloze: false,
                    },
                },
            );
            *global_anki.note_models_map_mut() = models.into();
            let mut decks = IndexMap::new();
            decks.insert("Default".to_string(), None);
            *global_anki.decks_map_mut() = decks.into();
        }

        let anki = ycd.anki();
        anki.select_deck(0).unwrap();
        anki.select_model(0).unwrap();
        anki.set_field_mappings(&[
            FieldIndex::Term(0),
            FieldIndex::Sentence(1),
            FieldIndex::Deinflections(2),
        ])
        .unwrap();

        let make_entry = |candidates: Vec<InflectionRuleChainCandidate>| TermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary: true,
            text_processor_rule_chain_candidates: Vec::new(),
            inflection_rule_chain_candidates: candidates,
            score: 0,
            frequency_order: 0,
            dictionary_alias: String::new(),
            dictionary_index: 0,
            source_term_exact_match_count: 1,
            match_primary_reading: false,
            max_original_text_length: 11,
            headwords: vec![TermHeadword {
                index: 0,
                term: "verängstigen".to_string(),
                reading: String::new(),
                sources: Vec::new(),
                tags: Vec::new(),
                word_classes: Vec::new(),
            }],
            definitions: Vec::new(),
            pronunciations: Vec::new(),
            frequencies: Vec::new(),
        };

        let empty_entry = make_entry(Vec::new());
        let empty_note = anki
            .build_note(&empty_entry, &NoteBuildOptions::default())
            .unwrap();
        let empty_json = serde_json::to_value(&empty_note).unwrap();
        assert!(empty_json["fields"].get("deinflections").is_none());

        let inflected_entry = make_entry(vec![
            InflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: vec![InflectionRule {
                    name: "past participle".to_string(),
                    description: None,
                }],
            },
            InflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: vec![InflectionRule {
                    name: "second-person plural imperative".to_string(),
                    description: None,
                }],
            },
        ]);

        let html_note = anki
            .build_note(&inflected_entry, &NoteBuildOptions::default())
            .unwrap();
        let html_json = serde_json::to_value(&html_note).unwrap();
        assert_eq!(
            html_json["fields"]["deinflections"],
            "<ul style=\"text-align: left;\"><li>past participle</li><li>second-person plural imperative</li></ul>"
        );

        let (payload, _) = anki
            .build_overwrite_note_payload(
                99,
                &inflected_entry,
                &NoteBuildOptions {
                    definition_format: DefinitionFormat::PlainText,
                    ..Default::default()
                },
            )
            .unwrap();
        let fields = payload.unwrap()["note"]["fields"].clone();
        assert_eq!(
            fields["deinflections"],
            "past participle, second-person plural imperative"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
