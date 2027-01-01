#[cfg(feature = "anki")]
use std::ops::{Deref, DerefMut};

use crate::backend::Backend;
use crate::Ptr;
use crate::Yomichan;
#[cfg(feature = "anki")]
use anki_direct::decks::DeckConfig;
#[cfg(feature = "anki")]
use anki_direct::model::FullModelDetails;
use better_default::Default;
#[cfg(feature = "anki")]
use derive_more::derive::{Deref, DerefMut, From};
use getset::{Getters, MutGetters, Setters};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::translator::{core::FindTermsMode, types::FindTermsSortOrder};

/// Global application-level options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GlobalOptions {
    /// Database-related global options.
    pub database: GlobalDatabaseOptions,
}

/// Global database-related options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GlobalDatabaseOptions {
    /// Whether prefix wildcards are supported in database queries.
    pub prefix_wildcards_supported: bool,
}

/// Global Yomichan Settings.
///
/// This struct holds all global configuration options for the Yomichan application,
/// including user profiles, current profile selection, and global Anki settings.
#[derive(
    Clone, Debug, PartialEq, Serialize, Deserialize, Default, Getters, MutGetters, Setters,
)]
#[serde(default)]
#[getset(get = "pub", get_mut = "pub", set = "pub")]
pub struct YomichanOptions {
    id: String,
    /// The version of the Yomichan application.
    pub version: String,
    /// A map of user-defined profiles, where each profile contains specific settings.
    /// The key is the profile name, and the value is a pointer to the `YomichanProfile`.
    pub profiles: IndexMap<String, Ptr<YomichanProfile>>,
    /// The index of the currently selected profile in the `profiles` map.
    pub current_profile: usize,
    /// Global application-level options.
    pub global: GlobalOptions,
    /// Global Anki-related options, shared across all profiles.
    #[cfg(feature = "anki")]
    pub anki: Ptr<GlobalAnkiOptions>,
    /// Preserved raw Anki options JSON when compiled without the `anki` feature.
    #[cfg(not(feature = "anki"))]
    #[getset(skip)]
    pub(crate) anki: serde_json::Value,
}

impl Yomichan {
    /// Returns a pointer to the global `YomichanOptions`.
    pub fn options(&self) -> Ptr<YomichanOptions> {
        self.backend.options.clone()
    }

    /// Read-only access to the currently active profile.
    pub fn with_profile<F, R>(&self, f: F) -> Result<R, crate::YomichanError>
    where
        F: FnOnce(&YomichanProfile) -> R,
    {
        let opts = self.backend.options.read();
        let profile_ptr = opts.get_current_profile()?;
        let profile = profile_ptr.read();
        Ok(f(&profile))
    }

    /// Mutably accesses the currently active profile.
    pub fn with_profile_mut<F, R>(&self, f: F) -> Result<R, crate::YomichanError>
    where
        F: FnOnce(&mut YomichanProfile) -> R,
    {
        let opts = self.backend.options.read();
        let profile_ptr = opts.get_current_profile()?;
        let mut profile = profile_ptr.write();
        Ok(f(&mut profile))
    }
}

impl YomichanOptions {
    /// Creates a new `YomichanOptions` instance with default settings.
    ///
    /// This includes a default profile named "Default" and default global Anki options.
    pub fn new() -> Self {
        #[cfg(feature = "anki")]
        let global_anki_options = Ptr::new(GlobalAnkiOptions::default());
        #[cfg(feature = "anki")]
        let default_profile = YomichanProfile::new("Default".to_string(), &global_anki_options);
        #[cfg(not(feature = "anki"))]
        let default_profile = YomichanProfile::with_name("Default".to_string());

        Self {
            id: "global_user_options".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            profiles: IndexMap::from_iter([("Default".into(), Ptr::new(default_profile))]),
            current_profile: 0,
            global: GlobalOptions::default(),
            #[cfg(feature = "anki")]
            anki: global_anki_options,
            #[cfg(not(feature = "anki"))]
            anki: serde_json::Value::Null,
        }
    }

    #[cfg(not(feature = "anki"))]
    pub(crate) fn set_anki_json(&mut self, val: serde_json::Value) {
        self.anki = val;
    }

    /// Serializes `self` as JSON bytes for database settings persistence.
    pub fn encode_json(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Decodes a persisted settings blob, supporting both current JSON settings and legacy
    /// `native_model` (`postcard`) v1/v2 blobs from older `.ycd` databases.
    pub fn decode_settings_blob(blob: &[u8]) -> Result<Self, String> {
        let mut opts = if blob
            .iter()
            .copied()
            .find(|b| !b.is_ascii_whitespace())
            .is_some_and(|b| b == b'{')
        {
            serde_json::from_slice::<Self>(blob)
                .map_err(|e| format!("Failed to decode JSON settings: {e}"))?
        } else {
            crate::settings::legacy_postcard::decode_legacy_options(blob.to_vec())?
        };

        #[cfg(feature = "anki")]
        {
            let shared_anki = opts.anki.clone();
            for profile_ptr in opts.profiles.values() {
                profile_ptr.with_ptr_mut(|profile| {
                    profile
                        .anki_options_mut()
                        .set_global_anki_options(shared_anki.clone());
                });
            }
        }
        let _ = &mut opts;

        Ok(opts)
    }

    /// Gets a [Ptr] to the currently selected profile by using [YomichanOptions::current_profile].
    ///
    /// # Returns
    /// - `Ok(Ptr<YomichanProfile>)` if the profile is found.
    /// - `Err(ProfileError::SelectedOutofBounds)` if the index is out of bounds.
    pub fn get_current_profile(&self) -> ProfileResult<Ptr<YomichanProfile>> {
        let Some((_name, pf)) = self.profiles.get_index(self.current_profile) else {
            return Err(ProfileError::SelectedOutofBounds {
                selected: *self.current_profile(),
                len: self.profiles.len(),
            });
        };
        Ok(pf.clone())
    }

    /// Gets a [Ptr] to a [YomichanProfile] by its name.
    ///
    /// # Arguments
    /// * `name` - The name of the profile to find.
    ///
    /// # Returns
    /// - `Ok(Ptr<YomichanProfile>)` if the profile is found.
    /// - `Err(ProfileError::ProfileNotFound)` if the profile does not exist.
    pub fn find_profile_by_name(&self, name: &str) -> ProfileResult<Ptr<YomichanProfile>> {
        let Some(ptr) = self.profiles.get(name) else {
            return Err(ProfileError::ProfileNotFound {
                find: name.into(),
                available: self.profiles().keys().cloned().collect::<Vec<String>>(),
            });
        };
        Ok(ptr.clone())
    }

    /// Sets the currently selected [YomichanProfile] via its name and returns it.
    ///
    /// # Arguments
    /// * `name` - The name of the profile to set as current.
    ///
    /// # Returns
    /// - `Ok((usize, &str, Ptr<YomichanProfile>))` containing the index, name, and pointer to the profile.
    /// - `Err(ProfileError::ProfileNotFound)` if the profile does not exist.
    pub fn get_profile_by_name_full(
        &self,
        name: &str,
    ) -> ProfileResult<(usize, &str, Ptr<YomichanProfile>)> {
        let (i, k, ptr) = {
            let profiles = self.profiles();
            let Some((i, k, ptr)) = profiles.get_full(name) else {
                return Err(ProfileError::ProfileNotFound {
                    find: name.into(),
                    available: self.profiles().keys().cloned().collect::<Vec<String>>(),
                });
            };
            (i, k, ptr)
        };
        Ok((i, k.as_str(), ptr.clone()))
    }

    /// Creates a new profile with the given name, copying settings from the "Default" profile.
    ///
    /// # Arguments
    /// * `name` - The name for the new profile.
    ///
    /// # Returns
    /// - `Ok(())` if the profile was created successfully.
    /// - `Err(ProfileError::ProfileAlreadyExists)` if a profile with the given name already exists.
    pub fn create_new_profile(&mut self, name: &str) -> ProfileResult<()> {
        if self.profiles.contains_key(name) {
            return Err(ProfileError::ProfileAlreadyExists {
                name: name.to_string(),
            });
        }

        // Get a read lock on the default profile to copy its contents
        let default_profile_data = self
            .profiles
            .get("Default")
            .map(|ptr| ptr.read_arc().clone())
            .unwrap_or_else(|| {
                #[cfg(feature = "anki")]
                {
                    YomichanProfile::new_default(&self.anki)
                }
                #[cfg(not(feature = "anki"))]
                {
                    YomichanProfile::with_name(name.to_string())
                }
            });

        let mut new_profile_data = default_profile_data;
        new_profile_data.name = name.to_string();

        // Create a new Ptr (Arc<RwLock<YomichanProfile>>) for the new profile
        let new_profile_ptr = Ptr::new(new_profile_data);

        self.profiles.insert(name.to_string(), new_profile_ptr);
        Ok(())
    }

    /// Creates a new profile with an auto generated name (uuid v7)
    /// Returns the name of the new profile
    pub fn create_new_profile_auto(&mut self) -> ProfileResult<String> {
        let name = uuid::Uuid::now_v7()
            .to_string()
            .chars()
            .take(7)
            .collect::<String>();
        let _ = self.create_new_profile(&name);
        Ok(name)
    }
}

impl Backend {
    /// Retrieves the currently selected `YomichanProfile`.
    ///
    /// # Returns
    /// - `Ok(Ptr<YomichanProfile>)` if the profile is successfully retrieved.
    /// - `Err(ProfileError)` if there is an issue accessing or finding the profile.
    pub fn get_current_profile(&self) -> ProfileResult<Ptr<YomichanProfile>> {
        let opts = self.options.read_arc();
        opts.get_current_profile()
    }
}

/// A type alias for results that may return a `ProfileError`.
pub type ProfileResult<T> = Result<T, ProfileError>;

/// Errors that can occur when managing or accessing `YomichanProfile`s.
#[derive(thiserror::Error, Debug)]
pub enum ProfileError {
    /// Indicates that the selected profile index is out of bounds.
    #[error("tried to index selected_profile[selected], but profiles.len() = {len}")]
    SelectedOutofBounds { selected: usize, len: usize },
    /// Indicates that a profile with the specified name was not found.
    #[error("[profile-not-found]: {find}; [available]: {available:?}")]
    ProfileNotFound {
        find: String,
        available: Vec<String>,
    },
    /// Indicates that a profile with the given name already exists.
    #[error("profile already exists: {name}")]
    ProfileAlreadyExists { name: String },
}

/// Represents a user-configurable profile within Yomichan.
///
/// Profiles allow users to customize various settings, such as dictionary preferences,
/// scanning behavior, and Anki integration, and switch between them easily.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Getters, MutGetters)]
#[serde(default)]
pub struct YomichanProfile {
    /// The name of the profile.
    pub name: String,
    // Browser-extension automatic profile switching conditions (unused by core library).
    // pub condition_groups: Vec<ProfileConditionGroup>,
    /// The specific options configured for this profile.
    #[getset(get = "pub", get_mut = "pub")]
    pub options: ProfileOptions,
}

impl YomichanProfile {
    /// Creates a new `YomichanProfile` with the given `name` and default options.
    pub fn with_name(name: String) -> Self {
        Self {
            name,
            options: ProfileOptions::default(),
        }
    }

    /// Creates a new `YomichanProfile` with default settings, linked to global Anki options.
    ///
    /// The profile name will be a randomly generated UUID prefix.
    #[cfg(feature = "anki")]
    pub fn new_default(global_anki_options: &Ptr<GlobalAnkiOptions>) -> Self {
        let mut default = Self::default();
        default.name = uuid::Uuid::new_v4().to_string().chars().take(5).collect();
        default.options = ProfileOptions::new_default(global_anki_options.clone());
        default
    }

    /// Creates a new `YomichanProfile` with a specified name and default options.
    ///
    /// # Arguments
    /// * `name` - The name for the new profile.
    /// * `global_anki_options` - A pointer to the global Anki options to associate with this profile.
    #[cfg(feature = "anki")]
    pub fn new(name: String, global_anki_options: &Ptr<GlobalAnkiOptions>) -> Self {
        Self {
            name,
            options: ProfileOptions::new_default(global_anki_options.clone()),
        }
    }

    /// Sets the language for this profile.
    ///
    /// # Arguments
    /// * `iso` - The ISO 639-1 code for the language (e.g., "ja" for Japanese, "en" for English).
    pub fn set_language(&mut self, iso: &str) {
        self.options.general.language = iso.to_string();
        self.options.translation.search_resolution = match iso {
            "ja" | "zh" | "yue" | "ko" => SearchResolution::Letter,
            _ => SearchResolution::Word,
        };
    }

    /// Extends the profile's dictionary options with new entries.
    ///
    /// # Arguments
    /// * `new` - An iterator of `(String, DictionaryOptions)` pairs to add or update.
    pub fn extend_dictionaries(
        &mut self,
        new: impl IntoIterator<Item = (String, DictionaryOptions)>,
    ) {
        self.options.dictionaries.extend(new);
    }

    /// Retrieves the `DictionaryOptions` for a specific dictionary by its name.
    ///
    /// # Arguments
    /// * `find` - The name of the dictionary to find.
    ///
    /// # Returns
    /// An `Option` containing a reference to `DictionaryOptions` if found, otherwise `None`.
    pub fn get_dictionary_options_from_name(&self, find: &str) -> Option<&DictionaryOptions> {
        self.options.dictionaries.get(find)
    }

    /// Returns a reference to the Anki options for this profile.
    #[cfg(feature = "anki")]
    pub fn anki_options(&self) -> &AnkiOptions {
        &self.options().anki
    }

    /// Returns a mutable reference to the Anki options for this profile.
    #[cfg(feature = "anki")]
    pub fn anki_options_mut(&mut self) -> &mut AnkiOptions {
        &mut self.options_mut().anki
    }
}

/* Browser-extension-only profile condition types (unused by core library; kept for future reference).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ProfileConditionGroup {
    pub conditions: Vec<ProfileCondition>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum ProfileConditionType {
    #[default]
    PopupLevel,
    Url,
    ModifierKeys,
    Flags,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ProfileCondition {
    pub condition_type: ProfileConditionType,
    pub operator: String,
    pub value: String,
}
*/

/// A struct used for managing Profiles
///
/// # Usage
/// Can be used for seperating profiles by language or user
#[derive(Clone, Debug, Serialize, PartialEq, Deserialize, Default, Getters, MutGetters)]
#[serde(default)]
#[getset(get = "pub", get_mut = "pub")]
pub struct ProfileOptions {
    #[getset(get = "pub", get_mut = "pub")]
    pub general: GeneralOptions,
    // pub popup_window: PopupWindowOptions,
    /// Options for audio playback and term audio resolution.
    pub audio: AudioOptions,
    pub scanning: ScanningOptions,
    pub translation: TranslationOptions,
    #[getset(get = "pub", get_mut = "pub")]
    pub dictionaries: IndexMap<String, DictionaryOptions>,
    // pub parsing: ParsingOptions,
    #[cfg(feature = "anki")]
    pub anki: AnkiOptions,
    #[cfg(not(feature = "anki"))]
    #[getset(skip)]
    pub(crate) anki: serde_json::Value,
    // pub sentence_parsing: SentenceParsingOptions,
    // pub inputs: InputsOptions,
    // pub clipboard: ClipboardOptions,
    // pub accessibility: AccessibilityOptions,
}
impl ProfileOptions {
    #[cfg(feature = "anki")]
    fn new_default(global_anki_options: Ptr<GlobalAnkiOptions>) -> Self {
        let mut default = Self::default();
        let anki_opts = &mut default.anki;
        anki_opts.global_anki_options = global_anki_options;
        default
    }
    /// Gets the main dictionary for this [YomichanProfile] from it's [ProfileOptions]
    pub fn main_dictionary(&self) -> &str {
        self.general.main_dictionary.as_str()
    }
    /// Updates the current dictionary and returns the previous one
    pub fn set_main_dictionary(&mut self, new: String) -> String {
        std::mem::replace(&mut self.general.main_dictionary, new)
    }
    /// Reorders `self.dictionaries` so keys in `ordered_names` come first in the
    /// given order (deduplicating duplicates; inserting a disabled default entry if
    /// a listed name was not yet present in the profile), followed by any remaining
    /// existing entries in their previous relative order.
    pub fn reorder_dictionaries(&mut self, ordered_names: &[String]) {
        let mut old = std::mem::take(&mut self.dictionaries);
        let mut reordered = IndexMap::with_capacity(old.len().max(ordered_names.len()));
        for name in ordered_names {
            if reordered.contains_key(name) {
                continue;
            }
            if let Some((k, v)) = old.shift_remove_entry(name) {
                reordered.insert(k, v);
            } else {
                let mut opts = DictionaryOptions::new(name.clone());
                opts.enabled = false;
                reordered.insert(name.clone(), opts);
            }
        }
        for (k, v) in old {
            reordered.insert(k, v);
        }
        self.dictionaries = reordered;
    }
}
impl YomichanProfile {
    /// Gets the main dictionary for this [YomichanProfile]
    pub fn main_dictionary(&self) -> &str {
        self.options.main_dictionary()
    }
    /// Updates the main dictionary and returns the previous one
    pub fn set_main_dictionary(&mut self, new: String) -> String {
        self.options.set_main_dictionary(new)
    }
    /// Gets a ref to this profiles dictionaries
    pub fn dictionaries(&self) -> &IndexMap<String, DictionaryOptions> {
        self.options.dictionaries()
    }
    pub fn dictionaries_mut(&mut self) -> &mut IndexMap<String, DictionaryOptions> {
        self.options.dictionaries_mut()
    }
    /// Reorders this profile's dictionaries to match `ordered_names`.
    pub fn reorder_dictionaries(&mut self, ordered_names: &[String]) {
        self.options.reorder_dictionaries(ordered_names);
    }
}

/// General application settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GeneralOptions {
    /// Whether the profile is enabled.
    pub enable: bool,
    /// The primary language for text processing (e.g., "ja" for Japanese).
    pub language: String,
    /// How search results are grouped and displayed.
    pub result_output_mode: FindTermsMode,
    /// Whether prefix wildcards are supported in search queries.
    pub prefix_wildcard_supported: bool,
    /// Whether to show debug information.
    pub debug_info: bool,
    /// The maximum number of results to display.
    pub max_results: u8,
    /// The name of the main dictionary to use.
    pub main_dictionary: String,
    /// The dictionary to sort frequency by.
    pub sort_frequency_dictionary: Option<String>,
    /// The order to sort frequency by.
    pub sort_frequency_dictionary_order: FindTermsSortOrder,
    /* Browser-extension-only popup/display fields (kept commented out for future reference):
    pub show_advanced: bool,
    pub font_family: String,
    pub font_size: u8,
    pub line_height: String,
    pub popup_display_mode: PopupDisplayMode,
    pub popup_width: u8,
    pub popup_height: u8,
    pub popup_horizontal_offset: u8,
    pub popup_vertical_offset: u8,
    pub popup_horizontal_offset2: u8,
    pub popup_vertical_offset2: u8,
    pub popup_horizontal_text_position: PopupHorizontalTextPosition,
    pub popup_vertical_text_position: PopupVerticalTextPosition,
    pub popup_scaling_factor: u8,
    pub popup_scale_relative_to_page_zoom: bool,
    pub popup_scale_relative_to_visual_viewport: bool,
    pub show_guide: bool,
    pub enable_context_menu_scan_selected: bool,
    pub compact_tags: bool,
    pub compact_glossaries: bool,
    pub popup_theme: PopupTheme,
    pub popup_outer_theme: PopupShadow,
    pub custom_popup_css: String,
    pub custom_popup_outer_css: String,
    pub enable_wanakana: bool,
    pub show_pitch_accent_downstep_notation: bool,
    pub show_pitch_accent_position_notation: bool,
    pub show_pitch_accent_graph: bool,
    pub show_iframe_popups_in_root_frame: bool,
    pub use_secure_popup_frame_url: bool,
    pub use_popup_shadow_dom: bool,
    pub use_popup_window: bool,
    pub popup_current_indicator_mode: PopupCurrentIndicatorMode,
    pub popup_action_bar_visibility: PopupActionBarVisibility,
    pub popup_action_bar_location: PopupActionBarLocation,
    pub frequency_display_mode: FrequencyDisplayStyle,
    pub term_display_mode: TermDisplayStyle,
    pub sticky_search_header: bool,
    */
}

/* Browser-extension-only popup window options (kept commented out for future reference).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct PopupWindowOptions {
    pub width: u8,
    pub height: u8,
    pub left: u8,
    pub top: u8,
    pub use_left: bool,
    pub use_top: bool,
    pub window_type: PopupWindowType,
    pub window_state: PopupWindowState,
}
*/

/// Fallback sound played when no term audio is available.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AudioFallbackSoundType {
    None,
    #[default]
    Click,
    Bloop,
}

/// Options for audio playback and term audio resolution.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AudioOptions {
    /// Whether audio playback is enabled.
    #[default(true)]
    pub enabled: bool,
    /// The volume for audio playback (0-100).
    #[default(100)]
    pub volume: u8,
    /// Whether audio should play automatically.
    pub auto_play: bool,
    /// Fallback sound type when no audio is found.
    pub fallback_sound_type: AudioFallbackSoundType,
    /// A list of audio sources to use, in order of preference.
    pub sources: Vec<AudioSourceOptions>,
    /// Whether Yomitan's default built-in audio sources (such as LanguagePod101) are enabled as fallbacks.
    #[default(true)]
    pub enable_default_audio_sources: bool,
}

/// Options for a single audio source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AudioSourceOptions {
    /// The type of audio source (e.g., LanguagePod101, Custom, CustomJson).
    pub audio_source_type: AudioSourceType,
    /// The URL for custom audio sources.
    pub url: String,
    /// The voice to use for text-to-speech sources.
    pub voice: String,
}

/// Options for text scanning behavior.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ScanningOptions {
    /// Whether to scan alphanumeric characters (if `false`, non-Japanese characters are stripped during lookup).
    pub alphanumeric: bool,
    /* Browser-extension-only scanning fields (kept commented out for future reference):
    pub inputs: Vec<ScanningInput>,
    pub prevent_middle_mouse: ScanningPreventMiddleMouseOptions,
    pub touch_input_enabled: bool,
    pub pointer_events_enabled: bool,
    pub select_text: bool,
    pub auto_hide_results: bool,
    pub delay: u8,
    pub hide_delay: u8,
    pub length: u8,
    pub deep_dom_scan: bool,
    pub popup_nesting_max_depth: u8,
    pub enable_popup_search: bool,
    pub enable_on_popup_expressions: bool,
    pub enable_on_search_page: bool,
    pub enable_search_tags: bool,
    pub layout_aware_scan: bool,
    pub match_type_prefix: bool,
    pub hide_popup_on_cursor_exit: bool,
    pub hide_popup_on_cursor_exit_delay: u8,
    pub normalize_css_zoom: bool,
    pub scan_alt_text: bool,
    */
}

/* Browser-extension-only scanning input types (kept commented out for future reference).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ScanningInput {
    pub include: String,
    pub exclude: String,
    pub types: ScanningInputTypes,
    pub options: ScanningInputOptions,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ScanningInputTypes {
    pub mouse: bool,
    pub touch: bool,
    pub pen: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ScanningInputOptions {
    pub show_advanced: bool,
    pub search_terms: bool,
    pub search_kanji: bool,
    pub scan_on_touch_move: bool,
    pub scan_on_touch_press: bool,
    pub scan_on_touch_release: bool,
    pub scan_on_touch_tap: bool,
    pub scan_on_pen_move: bool,
    pub scan_on_pen_hover: bool,
    pub scan_on_pen_release_hover: bool,
    pub scan_on_pen_press: bool,
    pub scan_on_pen_release: bool,
    pub prevent_touch_scrolling: bool,
    pub prevent_pen_scrolling: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ScanningPreventMiddleMouseOptions {
    pub on_web_pages: bool,
    pub on_popup_pages: bool,
    pub on_search_pages: bool,
    pub on_search_query: bool,
}
*/

/// Options for text translation and transformation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TranslationOptions {
    /// Whether to convert half-width characters.
    pub convert_half_width_characters: TranslationConvertType,
    /// Whether to convert numeric characters.
    pub convert_numeric_characters: TranslationConvertType,
    /// Whether to convert alphabetic characters to hiragana.
    pub alphabetic_to_hiragana: TranslationConvertType,
    /// Whether to convert hiragana to katakana.
    pub convert_hiragana_to_katakana: TranslationConvertType,
    /// Whether to convert katakana to hiragana.
    pub convert_katakana_to_hiragana: TranslationConvertType,
    /// Whether to collapse emphatic sequences.
    pub collapse_emphatic_sequences: TranslationCollapseEmphaticSequences,
    /// Options for text replacements.
    pub text_replacements: TranslationTextReplacementOptions,
    /// The resolution for search (Letter or Word).
    pub search_resolution: SearchResolution,
}

/// Defines the resolution for text search.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
/// # Example
///
/// `Letter`: A dog → _"A dog"_ | _"A do"_ | _"A d"_ | _"A"_.
///
/// `Word`: A dog → _"A dog"_ | _"A"_.
pub enum SearchResolution {
    #[default]
    Letter,
    Word,
}

/// Options for text replacements during translation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TranslationTextReplacementOptions {
    /// Whether to search the original text.
    pub search_original: bool,
    /// Groups of text replacement rules.
    pub groups: Vec<Vec<TranslationTextReplacementGroup>>,
}

/// A single text replacement rule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TranslationTextReplacementGroup {
    /// The pattern to search for.
    pub pattern: String,
    /// Whether the search should ignore case.
    pub ignore_case: bool,
    /// The replacement string.
    pub replacement: String,
}

/// Options specific to a single dictionary.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DictionaryOptions {
    /// The title of the dictionary.
    pub name: String,
    /// An alias for the dictionary, used for display purposes.
    pub alias: String,
    /// Whether or not the dictionary is enabled for lookups.
    pub enabled: bool,
    /// If `true`, definitions from this dictionary will be included in secondary searches
    /// when merging results from multiple dictionaries.
    ///
    /// # Merged Mode Example
    /// If you have two dictionaries, `Dict 1` and `Dict 2`:
    /// - Set the [`ResultOutputMode`] to `Group` results for the main dictionary entry.
    /// - Choose `Dict 1` as the main dictionary for merged mode.
    /// - Enable `allow_secondary_searches` on `Dict 2`.
    ///   (Can be enabled for multiple dictionaries).
    ///
    /// Yomichan_rs will now first perform an _initial_ lookup in `Dict 1`, fetching the grouped definition.
    /// It will then use the headwords from `Dict 1` to perform a secondary lookup in `Dict 2`,
    /// merging the two dictionary's definitions.
    pub allow_secondary_searches: bool,
    /// Controls how definitions from this dictionary are collapsed or expanded.
    ///
    /// Dictionary definitions can be collapsed if they exceed a certain line count,
    /// which may be useful for dictionaries with long definitions. There are five different modes:
    ///
    /// By default, the number of lines shown for a definition is 3.
    /// This can be configured by adjusting the Custom CSS `styles`;
    ///
    /// (Value can be a unitless integer or decimal number).
    pub definitions_collapsible: DictionaryDefinitionsCollapsible,
    /// When deinflecting words, only dictionary entries whose part-of-speech
    /// matches that expected by the deinflector will be shown.
    pub parts_of_speech_filter: bool,
    /// Whether deinflections from this dictionary will be used.
    pub use_deinflections: bool,
    /// Custom CSS styles to apply to the dictionary's definitions in the popup.
    ///
    /// # Example
    /// ```css
    /// /* Globally set the line count */
    /// :root {
    /// --collapsible-definition-line-count: 2;
    /// }
    ///
    /// /* Set the line count for a specific dictionary */
    /// .definition-item[data-dictionary='JMdict'] {
    /// --collapsible-definition-line-count: 2;
    /// }
    ///
    /// /* Spoiler-like functionality, use with Force collapsed mode */
    /// .definition-item[data-dictionary='JMdict'] .definition-item-inner.collapsible.collapsed {
    /// color: #000000;
    /// background-color: #000000;
    /// }
    /// ```
    pub styles: Option<String>,
}

impl DictionaryOptions {
    /// Creates a new `DictionaryOptions` instance with default values for a given dictionary name.
    pub fn new(dict_name: String) -> Self {
        DictionaryOptions {
            name: dict_name.clone(),
            alias: dict_name,
            enabled: true,
            allow_secondary_searches: false,
            definitions_collapsible: DictionaryDefinitionsCollapsible::Expanded,
            parts_of_speech_filter: true,
            use_deinflections: true,
            styles: None,
        }
    }
}

/* Browser-extension-only parsing options (kept commented out for future reference).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ParsingOptions {
    pub enable_scanning_parser: bool,
    pub enable_mecab_parser: bool,
    pub selected_parser: Option<String>,
    pub term_spacing: bool,
    pub reading_mode: ParsingReadingMode,
}
*/

/// A map for caching discovered Anki decks.
///
/// This struct stores a collection of `DeckConfig` objects, indexed by their names,
/// and keeps track of the currently selected deck.
#[cfg(feature = "anki")]
#[derive(
    Clone, Serialize, Deserialize, Debug, PartialEq, Default, Setters, Getters, MutGetters,
)]
#[serde(default)]
#[getset(get = "pub", set = "pub", get_mut = "pub")]
pub struct DecksMap {
    /// The underlying map storing deck configurations.
    map: IndexMap<String, Option<DeckConfig>>,
    /// The index of the currently selected deck within the map.
    selected: usize,
}

#[cfg(feature = "anki")]
impl From<IndexMap<String, Option<DeckConfig>>> for DecksMap {
    fn from(map: IndexMap<String, Option<DeckConfig>>) -> Self {
        Self { map, selected: 0 }
    }
}

#[cfg(feature = "anki")]
impl DecksMap {
    /// Returns the currently selected `DeckConfig`.
    ///
    /// # Returns
    /// An `Option` containing a tuple of `(index, name, &DeckConfig)` if a deck is selected,
    /// otherwise `None`.
    pub fn selected_deck(&self) -> Option<(usize, &str, &Option<DeckConfig>)> {
        let i = self.selected;
        let (name, config) = self.map.get_index(i)?;
        Some((i, name.as_str(), config))
    }
}

#[cfg(feature = "anki")]
impl Deref for DecksMap {
    type Target = IndexMap<String, Option<DeckConfig>>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

#[cfg(feature = "anki")]
impl DerefMut for DecksMap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.map
    }
}

/// Represents a specific field type within an Anki note.
#[cfg(feature = "anki")]
#[derive(Clone, Copy, Debug)]
pub enum AnkiField {
    Term,
    Reading,
    Sentence,
    Definition,
    TermAudio,
    SentenceAudio,
    Image,
    Frequency,
    Deinflections,
}

/// Represents an index mapping for an Anki field.
#[cfg(feature = "anki")]
#[derive(Clone, Copy, Debug)]
pub enum FieldIndex {
    Term(usize),
    Reading(usize),
    Sentence(usize),
    Definition(usize),
    TermAudio(usize),
    SentenceAudio(usize),
    Image(usize),
    Frequency(usize),
    Deinflections(usize),
}

/// Defines Anki field types that correspond to a [DictionaryTermEntry] for making notes.
#[cfg(feature = "anki")]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AnkiTermFieldType {
    Term(String),
    Reading(String),
    Sentence(String),
    Definition(String),
    TermAudio(String),
    SentenceAudio(String),
    Image(String),
    Frequency(String),
    Deinflections(String),
}

#[cfg(feature = "anki")]
impl AnkiTermFieldType {
    /// Returns the target Anki field name for this mapping.
    pub fn field_name(&self) -> &str {
        match self {
            AnkiTermFieldType::Term(name)
            | AnkiTermFieldType::Reading(name)
            | AnkiTermFieldType::Sentence(name)
            | AnkiTermFieldType::Definition(name)
            | AnkiTermFieldType::TermAudio(name)
            | AnkiTermFieldType::SentenceAudio(name)
            | AnkiTermFieldType::Image(name)
            | AnkiTermFieldType::Frequency(name)
            | AnkiTermFieldType::Deinflections(name) => name.as_str(),
        }
    }

    /// Validates that every mapped field name exists in `model.fields`.
    pub fn validate_for_model(
        mappings: &[AnkiTermFieldType],
        model: &FullModelDetails,
    ) -> Result<(), AnkiFieldsError> {
        for mapping in mappings {
            let field = mapping.field_name();
            if !model.fields.iter().any(|f| f == field) {
                return Err(AnkiFieldsError::FieldNotFound {
                    model: model.name.clone(),
                    field: field.to_string(),
                });
            }
        }
        Ok(())
    }

    /// Converts a slice of user-provided `FieldIndex` mappings into a persistent,
    /// name-based `Vec<AnkiTermFieldType>`.
    ///
    /// This function acts as the bridge between a simple, user-friendly input format
    /// (mapping by index) and a robust internal storage format (mapping by field name).
    /// It validates that each index provided by the user is valid for the given Anki model.
    ///
    /// # Arguments
    ///
    /// * `mappings`: A slice of `FieldIndex` enums provided by the user.
    /// * `model`: The specific `FullModelDetails` for the Anki note type being configured.
    ///
    /// # Returns
    ///
    /// * `Ok(Vec<AnkiTermFieldType>)`: A vector of the successfully resolved field types.
    /// * `Err(AnkiFieldsError)`: An error indicating an invalid index or other issue.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use anki_direct::model::FullModelDetails;
    /// use yomichan_rs::settings::{AnkiTermFieldType, FieldIndex};
    ///
    /// let model = FullModelDetails {
    ///     name: "MyModel".into(),
    ///     fields: vec!["Expression".into(), "Meaning".into(), "Reading".into()],
    ///     // ... other details
    /// };
    ///
    /// let user_mappings = &[FieldIndex::Term(0), FieldIndex::Definition(1)];
    ///
    /// let persistent_fields = AnkiTermFieldType::from_field_indices(user_mappings, &model).unwrap();
    ///
    /// assert_eq!(persistent_fields, vec![
    ///     AnkiTermFieldType::Term("Expression".to_string()),
    ///     AnkiTermFieldType::Definition("Meaning".to_string()),
    /// ]);
    /// ```
    pub fn from_field_indices(
        mappings: &[FieldIndex],
        model: &FullModelDetails,
    ) -> Result<Vec<AnkiTermFieldType>, AnkiFieldsError> {
        let anki_model_fields = &model.fields;
        let mut resolved_fields = Vec::with_capacity(mappings.len());

        for mapping in mappings {
            // 1. Deconstruct the user's mapping to get the index and the constructor function.
            let (index, constructor): (usize, fn(String) -> AnkiTermFieldType) = match *mapping {
                FieldIndex::Term(i) => (i, AnkiTermFieldType::Term),
                FieldIndex::Reading(i) => (i, AnkiTermFieldType::Reading),
                FieldIndex::Sentence(i) => (i, AnkiTermFieldType::Sentence),
                FieldIndex::Definition(i) => (i, AnkiTermFieldType::Definition),
                FieldIndex::TermAudio(i) => (i, AnkiTermFieldType::TermAudio),
                FieldIndex::SentenceAudio(i) => (i, AnkiTermFieldType::SentenceAudio),
                FieldIndex::Image(i) => (i, AnkiTermFieldType::Image),
                FieldIndex::Frequency(i) => (i, AnkiTermFieldType::Frequency),
                FieldIndex::Deinflections(i) => (i, AnkiTermFieldType::Deinflections),
            };

            // 2. Use the index to look up the field name from the model.
            //    If the index is out of bounds, return an error with the invalid index.
            let field_name = match anki_model_fields.get(index) {
                Some(name) => name.clone(),
                None => {
                    return Err(AnkiFieldsError::ModelFieldsOutOfBounds {
                        model: model.name.clone(),
                        index,
                        fields_len: anki_model_fields.len(),
                    })
                }
            };

            // 3. Call the constructor with the now-validated field name and add it to the result.
            resolved_fields.push(constructor(field_name));
        }

        Ok(resolved_fields)
    }
}

/// A map for caching discovered Anki note models.
///
/// This struct stores a collection of `FullModelDetails` objects, indexed by their names,
/// and keeps track of the currently selected model.
#[cfg(feature = "anki")]
#[derive(
    Clone,
    Serialize,
    Deserialize,
    Debug,
    PartialEq,
    Default,
    Setters,
    Getters,
    MutGetters,
    Deref,
    From,
    DerefMut,
)]
#[serde(default)]
#[getset(get = "pub", set = "pub", get_mut = "pub")]
pub struct NoteModelsMap {
    /// The underlying map storing note model details.
    #[deref]
    #[deref_mut]
    map: IndexMap<String, FullModelDetails>,
    /// The index of the currently selected note model within the map.
    selected: usize,
}

#[cfg(feature = "anki")]
impl NoteModelsMap {
    /// Moves the inner `IndexMap` out of itself and returns it.
    pub fn take_map(self) -> IndexMap<String, FullModelDetails> {
        self.map
    }

    #[deprecated(
        note = "use each YomichanProfile's AnkiOptions to select from the GlobalAnkiOptions maps"
    )]
    /// Returns the currently selected `NoteModelNode`.
    pub fn selected_note(&self) -> Option<NoteModelNode<'_>> {
        let i = self.selected;
        let (name, details) = self.map.get_index(i)?;
        let node: NoteModelNode<'_> = (i, name.as_str(), details).into();
        Some(node)
    }
}

#[cfg(feature = "anki")]
impl From<IndexMap<String, FullModelDetails>> for NoteModelsMap {
    fn from(map: IndexMap<String, FullModelDetails>) -> Self {
        Self { map, selected: 0 }
    }
}

#[cfg(feature = "anki")]
impl<'n> From<(usize, &'n str, &'n FullModelDetails)> for NoteModelNode<'n> {
    fn from(value: (usize, &'n str, &'n FullModelDetails)) -> Self {
        NoteModelNode(value)
    }
}

/// A node representing a selected Anki note model.
#[cfg(feature = "anki")]
#[derive(Clone, Debug, PartialEq, Getters, Setters, MutGetters, DerefMut, Deref)]
pub struct NoteModelNode<'n>((usize, &'n str, &'n FullModelDetails));

/// Struct for global Anki options that caches note models and decks from AnkiConnect.
#[cfg(feature = "anki")]
#[derive(
    Clone, Debug, Getters, Setters, MutGetters, Serialize, Deserialize, PartialEq, Default,
)]
#[serde(default)]
#[getset(get = "pub", get_mut = "pub")]
pub struct GlobalAnkiOptions {
    /// A map of available Anki note models.
    note_models_map: NoteModelsMap,
    /// A map of available Anki decks.
    decks_map: DecksMap,
}

#[cfg(feature = "anki")]
impl GlobalAnkiOptions {
    /// Retrieves the selected note model by its index.
    ///
    /// # Arguments
    /// * `i` - The index of the model to retrieve.
    ///
    /// # Returns
    /// - `Ok((&str, &FullModelDetails))` containing the model's name and details.
    /// - `Err(AnkiFieldsError::ModelOutOfBounds)` if the index is out of bounds.
    pub fn get_selected_model(
        &self,
        i: usize,
    ) -> Result<(&str, &FullModelDetails), AnkiFieldsError> {
        let map = self.note_models_map();
        map.get_index(i)
            .map(|(k, v)| (k.as_str(), v))
            .ok_or(AnkiFieldsError::ModelOutOfBounds(i))
    }

    /// Retrieves the selected deck by its index.
    ///
    /// # Arguments
    /// * `i` - The index of the deck to retrieve.
    ///
    /// # Returns
    /// - `Ok((&str, &Option<DeckConfig>))` containing the deck's name and configuration.
    /// - `Err(AnkiFieldsError::DeckOutOfBounds)` if the index is out of bounds.
    pub fn get_selected_deck(
        &self,
        i: usize,
    ) -> Result<(&str, &Option<DeckConfig>), AnkiFieldsError> {
        let map = self.decks_map();
        map.get_index(i)
            .map(|(k, v)| (k.as_str(), v))
            .ok_or(AnkiFieldsError::DeckOutOfBounds(i))
    }

    /// Finds a note model by its name.
    ///
    /// # Arguments
    /// * `name` - The name of the model to find.
    ///
    /// # Returns
    /// - `Ok((usize, &str, &FullModelDetails))` containing the model's index, name, and details.
    /// - `Err(AnkiFieldsError::ModelNotFound)` if the model is not found.
    pub fn find_model_by_name(
        &self,
        name: &str,
    ) -> Result<(usize, &str, &FullModelDetails), AnkiFieldsError> {
        let map = self.note_models_map();
        map.get_full(name)
            .map(|(i, k, v)| (i, k.as_str(), v))
            .ok_or(AnkiFieldsError::ModelNotFound(name.to_string()))
    }

    /// Finds a deck by its name.
    ///
    /// # Arguments
    /// * `name` - The name of the deck to find.
    ///
    /// # Returns
    /// - `Ok((usize, &str, &Option<DeckConfig>))` containing the deck's index, name, and configuration.
    /// - `Err(AnkiFieldsError::DeckNotFound)` if the deck is not found.
    pub fn find_deck_by_name(
        &self,
        name: &str,
    ) -> Result<(usize, &str, &Option<DeckConfig>), AnkiFieldsError> {
        let map = self.decks_map();
        map.get_full(name)
            .map(|(i, k, v)| (i, k.as_str(), v))
            .ok_or(AnkiFieldsError::DeckNotFound(name.to_string()))
    }
}

/// Errors that can occur when interacting with Anki fields or models.
#[cfg(feature = "anki")]
#[derive(thiserror::Error, Debug)]
pub enum AnkiFieldsError {
    /// Indicates that Anki fields are uninitialized.
    #[error("unitialized yomichan anki fields")]
    Uninitialized,
    /// Indicates that a global Anki model index is out of bounds.
    #[error("global anki models at index [{0}] is out of bounds")]
    ModelOutOfBounds(usize),
    /// Indicates that a global Anki deck index is out of bounds.
    #[error("global anki decks at index [{0}] is out of bounds")]
    DeckOutOfBounds(usize),
    /// Indicates that a note model with the specified name was not found.
    #[error("GlobalAnkiOptions.note_models_map doesn't contain a note with name: {0}")]
    ModelNotFound(String),
    /// Indicates that a deck with the specified name was not found.
    #[error("GlobalAnkiOptions.decks_map doesn't contain a deck with name: {0}")]
    DeckNotFound(String),
    /// Indicates that an attempted field index is out of bounds for a given Anki model.
    #[error("[ankimodel::{model}] attempted to index field [{index}], but model only has {fields_len} fields")]
    ModelFieldsOutOfBounds {
        model: String,
        index: usize,
        fields_len: usize,
    },
    /// Indicates that a named field does not exist on the selected Anki model.
    #[error("[ankimodel::{model}] field '{field}' does not exist")]
    FieldNotFound { model: String, field: String },
}

/// Type to cache Anki note creation options.
#[cfg(feature = "anki")]
#[derive(
    Clone, Default, Debug, PartialEq, Serialize, Deserialize, Getters, Setters, MutGetters,
)]
#[serde(default)]
#[getset(get = "pub", get_mut = "pub", set = "pub")]
pub struct AnkiFields {
    /// A vector of `AnkiTermFieldType` that maps term result information to selected model fields.
    fields: Vec<AnkiTermFieldType>,
    /// The index of the selected note model to use when creating notes.
    selected_model: usize,
    /// The index of the selected deck to add notes to.
    selected_deck: usize,
}

/// Options for Anki integration.
#[cfg(feature = "anki")]
#[derive(
    Clone, Debug, PartialEq, Serialize, Deserialize, Default, Getters, Setters, MutGetters,
)]
#[serde(default)]
#[getset(get = "pub", set = "pub")]
pub struct AnkiOptions {
    /// Whether Anki integration is enabled.
    enable: bool,
    /// The AnkiConnect server address.
    #[default("8765".into())]
    server: String,
    /// Tags to apply to new Anki cards.
    tags: Vec<String>,
    /// Options for taking screenshots for Anki cards.
    screenshot: AnkiScreenshotOptions,
    /// A pointer to global Anki options, shared across profiles.
    global_anki_options: Ptr<GlobalAnkiOptions>,
    /// Pre-mapped fields that specify which Anki field to insert term data.
    #[getset(get_mut = "pub")]
    anki_fields: Option<AnkiFields>,
    /// The scope for duplicate checking.
    duplicate_scope: AnkiDuplicateScope,
    /// Whether to check all models for duplicates.
    duplicate_scope_check_all_models: bool,
    /// The behavior when a duplicate is detected.
    duplicate_behavior: AnkiDuplicateBehavior,
    /// Whether to check for duplicates before adding new cards.
    #[default(true)]
    check_for_duplicates: bool,
    /// Templates for Anki fields.
    field_templates: Vec<String>,
    /// Whether to suspend new cards.
    suspend_new_cards: bool,
    /// Options for displaying Anki tags.
    display_tags: AnkiDisplayTags,
    /// The GUI mode for the Anki note viewer window.
    note_gui_mode: AnkiNoteGuiMode,
    /// The API key for AnkiConnect.
    api_key: String,
    /// The maximum time (in milliseconds) before an idle download will be cancelled; 0 = no limit.
    ///
    /// Audio files can be downloaded from remote servers when creating Anki cards,
    /// and sometimes these downloads can stall due to server or internet connectivity issues.
    /// When this setting has a non-zero value, if a download has stalled for longer
    /// than the time specified, the download will be cancelled.
    #[default(2000)]
    download_timeout: u32,
}

/// Options for creating an Anki note.
#[cfg(feature = "anki")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Getters, Setters)]
#[serde(default)]
#[getset(get = "pub", set = "pub")]
pub struct AnkiNoteOptions {
    /// The name of the Anki deck to add the note to.
    pub deck: String,
    /// The name of the Anki note model to use.
    pub model: String,
    /// A map of field names to their corresponding values for the Anki note.
    pub fields: AnkiNoteFields,
}

/// Options for taking screenshots for Anki cards.
#[cfg(feature = "anki")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AnkiScreenshotOptions {
    /// The format of the screenshot (PNG or JPEG).
    pub format: AnkiScreenshotFormat,
    /// The quality of the screenshot (0-100).
    pub quality: u8,
}

/// A type alias for an `IndexMap` representing Anki note fields.
#[cfg(feature = "anki")]
pub type AnkiNoteFields = IndexMap<String, String>;

/* Browser-extension-only sentence parsing, hotkey, clipboard, and accessibility options (kept commented out for future reference).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct SentenceParsingOptions {
    pub scan_extent: u16,
    pub termination_character_mode: SentenceTerminationCharacterMode,
    pub termination_characters: Vec<SentenceParsingTerminationCharacterOption>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct SentenceParsingTerminationCharacterOption {
    pub enabled: bool,
    pub character1: String,
    pub character2: Option<String>,
    pub include_character_at_start: bool,
    pub include_character_at_end: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct InputsOptions {
    pub hotkeys: Vec<InputsHotkeyOptions>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct InputsHotkeyOptions {
    pub action: String,
    pub argument: String,
    pub key: Option<String>,
    pub modifiers: Vec<InputsHotkeyModifier>,
    pub scopes: Vec<InputsHotkeyScope>,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClipboardOptions {
    pub enable_background_monitor: bool,
    pub enable_search_page_monitor: bool,
    pub auto_search_content: bool,
    pub maximum_search_length: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AccessibilityOptions {
    pub force_google_docs_html_rendering: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PreventMiddleMouseOptions {
    pub on_web_pages: bool,
    pub on_popup_pages: bool,
    pub on_search_pages: bool,
    pub on_search_query: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ResultOutputMode {
    Split,
    #[default]
    Group,
    Merge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupDisplayMode {
    #[default]
    Default,
    FullWidth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupHorizontalTextPosition {
    #[default]
    Below,
    Above,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupVerticalTextPosition {
    #[default]
    Before,
    After,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupTheme {
    Light,
    #[default]
    Dark,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupActionBarVisibility {
    #[default]
    Auto,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupActionBarLocation {
    #[default]
    Top,
    Right,
    Bottom,
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupShadow {
    Light,
    #[default]
    Dark,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupCurrentIndicatorMode {
    None,
    Asterisk,
    Triangle,
    #[default]
    VerticalBarLeft,
    VerticalBarRight,
    DotLeft,
    DotRight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FrequencyDisplayStyle {
    Tags,
    TagsGrouped,
    SplitTags,
    #[default]
    SplitTagsGrouped,
    InlineList,
    List,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TermDisplayStyle {
    #[default]
    Ruby,
    RubyAndReading,
    TermAndReading,
    TermOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortFrequencyDictionaryOrder {
    Occurance,
    #[default]
    Rank,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupWindowType {
    Normal,
    #[default]
    Popup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PopupWindowState {
    #[default]
    Normal,
    Maximized,
    Fullscreen,
}
*/

/// When searching for audio, the sources are checked in order until the first valid source is found.
/// This allows for selecting a fallback source if the first choice is not available.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AudioSourceType {
    #[serde(alias = "jpod101")]
    Jpod101,
    #[default]
    #[serde(alias = "Jpod101Alternate", alias = "language-pod-101")]
    LanguagePod101,
    #[serde(alias = "jisho")]
    Jisho,
    #[serde(alias = "lingua-libre")]
    LinguaLibre,
    #[serde(alias = "wiktionary")]
    Wiktionary,
    #[serde(alias = "text-to-speech")]
    TextToSpeech,
    #[serde(alias = "text-to-speech-reading")]
    TextToSpeechReading,
    #[serde(alias = "custom")]
    Custom,
    #[serde(alias = "custom-json")]
    CustomJson,
}

/// Defines how characters are converted during translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TranslationConvertType {
    #[default]
    False,
    True,
    Variant,
}

/// Defines how emphatic sequences are collapsed during translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TranslationCollapseEmphaticSequences {
    #[default]
    False,
    True,
    Full,
}

/// Customize dictionary collapsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum DictionaryDefinitionsCollapsible {
    /// Definitions will not be collapsed.
    NotCollapsible,
    /// Definitions will show a collapse button if their size exceeds the max height,
    /// and they will be collapsed by default.
    #[default]
    Expanded,
    /// Definitions will show a collapse button if their size exceeds the max height,
    /// and they will be expanded by default.
    Collapsed,
    /// Definitions will always show a collapse button,
    /// and they will be collapsed by default.
    ForceCollapsed,
    ///  Definitions will always show a collapse button,
    ///  and they will be expanded by default.
    ForceExpanded,
}

/* Browser-extension-only parsing/anki/hotkey enums (kept commented out for future reference).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ParsingReadingMode {
    #[default]
    Hiragana,
    Katakana,
    Romaji,
    DictionaryReading,
    None,
}
*/

/// Adjust the format and quality of screenshots created for cards.
#[cfg(feature = "anki")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AnkiScreenshotFormat {
    #[default]
    Png,
    Jpeg,
}

/// A card is considered a duplicate if the value of the first field matches that of any other card.
/// By default, this check will include cards across all decks in a collection,
/// but this constraint can be relaxed by using either the Deck or Deck root option.
///
/// The Deck option will only check for duplicates in the target deck.
/// The Deck root option will additionally check for duplicates in all child decks of the root deck.
/// This allows adding cards that are unique for decks including a subdeck structure.
/// For decks which don't have any parent-child hierarchy, both options function the same.
#[cfg(feature = "anki")]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum AnkiDuplicateScope {
    #[default]
    Collection,
    Deck,
    DeckRoot,
}

/// When a duplicate is detected.
#[cfg(feature = "anki")]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum AnkiDuplicateBehavior {
    #[default]
    Prevent,
    Overwrite,
    New,
}

/// Show card tags.
///
/// When coming across a word that is already in an Anki deck,
/// a button will appear that shows the tags the card has.
///
/// If set to `Non-Standard`, all tags that are included in the Card tags option will be filtered out from the list.
/// If no tags remain after filtering, then the button will not be shown.
#[cfg(feature = "anki")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum AnkiDisplayTags {
    #[default]
    Never,
    Always,
    NonStandard,
}

/// Note viewer window.
///
/// Clicking the View added note button shows this window.
///
/// AnkiConnect releases after around `2022-05-29` support a new note editor window-
/// which can be shown when clicking the View added note button.
/// This can be tested using the buttons below.
///
/// _If an error occurs, [Anki](https://apps.ankiweb.net/) and/or [AnkiConnect](https://ankiweb.net/shared/info/2055492159) may need to be updated_.
#[cfg(feature = "anki")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum AnkiNoteGuiMode {
    #[default]
    CardBrowser,
    NoteEditor,
}

/* Browser-extension-only sentence termination & hotkey enums (kept commented out for future reference).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum SentenceTerminationCharacterMode {
    #[default]
    Custom,
    CustomNoNewlines,
    Newlines,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum InputsHotkeyModifier {
    NoKey,
    Alt,
    Ctrl,
    #[default]
    Shift,
    Meta,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum InputsHotkeyScope {
    #[default]
    Popup,
    Search,
    Web,
}
*/

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    #[ignore]
    fn create_new_profile_shares_dictionaries() {
        let mut options = YomichanOptions::new();
        let dict_name = "test_dict".to_string();
        let dict_opts = DictionaryOptions::new(dict_name.clone());

        // Add a dictionary to the default profile
        {
            let default_profile = options.get_current_profile().unwrap();
            let mut default_profile_write = default_profile.write_arc();
            default_profile_write
                .options
                .dictionaries
                .insert(dict_name.clone(), dict_opts);
        }

        let new_profile_name = "Test Profile";
        assert!(options.create_new_profile(new_profile_name).is_ok());

        // Check that the new profile exists
        let new_profile_ptr = options.find_profile_by_name(new_profile_name).unwrap();
        let new_profile = new_profile_ptr.read_arc();
        assert_eq!(new_profile.name, new_profile_name);

        // Check that the dictionary was copied
        assert!(new_profile.options.dictionaries.contains_key(&dict_name));
        assert_eq!(new_profile.options.dictionaries.len(), 1);

        // Try to create a profile with the same name, should fail
        let result = options.create_new_profile(new_profile_name);
        assert!(matches!(
            result,
            Err(ProfileError::ProfileAlreadyExists { .. })
        ));
    }

    #[test]
    fn reorder_dictionaries_preserves_options_and_order() {
        let mut profile_opts = ProfileOptions::default();

        let mut dict_a = DictionaryOptions::new("Dict A".to_string());
        dict_a.enabled = true;
        dict_a.alias = "Alias A".to_string();

        let mut dict_b = DictionaryOptions::new("Dict B".to_string());
        dict_b.enabled = false;
        dict_b.alias = "Alias B".to_string();

        let mut dict_c = DictionaryOptions::new("Dict C".to_string());
        dict_c.enabled = true;
        dict_c.alias = "Alias C".to_string();

        profile_opts.dictionaries.insert("Dict A".to_string(), dict_a);
        profile_opts.dictionaries.insert("Dict B".to_string(), dict_b);
        profile_opts.dictionaries.insert("Dict C".to_string(), dict_c);

        let order = vec![
            "Dict C".to_string(),
            "Dict A".to_string(),
            "Dict C".to_string(),
            "Unknown".to_string(),
        ];
        profile_opts.reorder_dictionaries(&order);

        let keys: Vec<String> = profile_opts.dictionaries.keys().cloned().collect();
        assert_eq!(keys, vec!["Dict C", "Dict A", "Unknown", "Dict B"]);

        assert!(profile_opts.dictionaries["Dict C"].enabled);
        assert_eq!(profile_opts.dictionaries["Dict C"].alias, "Alias C");
        assert!(profile_opts.dictionaries["Dict A"].enabled);
        assert_eq!(profile_opts.dictionaries["Dict A"].alias, "Alias A");
        assert!(!profile_opts.dictionaries["Unknown"].enabled);
        assert!(!profile_opts.dictionaries["Dict B"].enabled);
        assert_eq!(profile_opts.dictionaries["Dict B"].alias, "Alias B");
    }

    #[test]
    fn reorder_dictionaries_survives_json_roundtrip() {
        let mut options = YomichanOptions::new();
        {
            let prof_ptr = options.get_current_profile().unwrap();
            let mut prof = prof_ptr.write_arc();
            for name in ["Alpha", "Beta", "Gamma"] {
                prof.dictionaries_mut()
                    .insert(name.to_string(), DictionaryOptions::new(name.to_string()));
            }
            prof.reorder_dictionaries(&[
                "Gamma".to_string(),
                "Alpha".to_string(),
                "Beta".to_string(),
            ]);
        }

        let encoded = options.encode_json().expect("encode YomichanOptions JSON");
        let decoded = YomichanOptions::decode_settings_blob(&encoded)
            .expect("decode YomichanOptions JSON");
        let prof_ptr = decoded.get_current_profile().unwrap();
        let prof = prof_ptr.read_arc();
        let keys: Vec<String> = prof.dictionaries().keys().cloned().collect();
        assert_eq!(keys, vec!["Gamma", "Alpha", "Beta"]);
    }

    #[test]
    fn json_settings_ignores_legacy_browser_fields() {
        let legacy_json = br#"{
            "id": "global_user_options",
            "version": "0.0.14",
            "current_profile": 0,
            "profiles": {
                "Default": {
                    "name": "Default",
                    "condition_groups": [],
                    "options": {
                        "general": {
                            "language": "de",
                            "main_dictionary": "DE-EN",
                            "font_family": "sans-serif",
                            "popup_width": 400
                        },
                        "popup_window": { "width": 100 },
                        "parsing": { "term_spacing": true },
                        "clipboard": { "enable_background_monitor": false }
                    }
                }
            }
        }"#;
        let decoded =
            YomichanOptions::decode_settings_blob(legacy_json).expect("decode legacy JSON");
        let prof = decoded.get_current_profile().unwrap();
        let prof = prof.read();
        assert_eq!(prof.options.general.language, "de");
        assert_eq!(prof.options.general.main_dictionary, "DE-EN");
    }
}
