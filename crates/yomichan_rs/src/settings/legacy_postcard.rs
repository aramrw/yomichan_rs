//! Backward-compatible one-way decoder for legacy `native_model` (`postcard`) `YomichanOptions`
//! blobs (schema v1 and v2) stored in older `.ycd` databases.

use indexmap::IndexMap;
use native_model::native_model;
use serde::{Deserialize, Serialize};

use crate::settings::core::{
    AudioFallbackSoundType, AudioOptions, AudioSourceOptions, DictionaryOptions, GeneralOptions,
    GlobalOptions, ProfileOptions, ScanningOptions, TranslationOptions, YomichanOptions,
    YomichanProfile,
};
use crate::translator::{core::FindTermsMode, types::FindTermsSortOrder};
use crate::Ptr;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyGeneralOptions {
    enable: bool,
    language: String,
    result_output_mode: FindTermsMode,
    prefix_wildcard_supported: bool,
    debug_info: bool,
    max_results: u8,
    _show_advanced: bool,
    _font_family: String,
    _font_size: u8,
    _line_height: String,
    _popup_display_mode: u32,
    _popup_width: u8,
    _popup_height: u8,
    _popup_horizontal_offset: u8,
    _popup_vertical_offset: u8,
    _popup_horizontal_offset2: u8,
    _popup_vertical_offset2: u8,
    _popup_horizontal_text_position: u32,
    _popup_vertical_text_position: u32,
    _popup_scaling_factor: u8,
    _popup_scale_relative_to_page_zoom: bool,
    _popup_scale_relative_to_visual_viewport: bool,
    _show_guide: bool,
    _enable_context_menu_scan_selected: bool,
    _compact_tags: bool,
    _compact_glossaries: bool,
    main_dictionary: String,
    _popup_theme: u32,
    _popup_outer_theme: u32,
    _custom_popup_css: String,
    _custom_popup_outer_css: String,
    _enable_wanakana: bool,
    _show_pitch_accent_downstep_notation: bool,
    _show_pitch_accent_position_notation: bool,
    _show_pitch_accent_graph: bool,
    _show_iframe_popups_in_root_frame: bool,
    _use_secure_popup_frame_url: bool,
    _use_popup_shadow_dom: bool,
    _use_popup_window: bool,
    _popup_current_indicator_mode: u32,
    _popup_action_bar_visibility: u32,
    _popup_action_bar_location: u32,
    _frequency_display_mode: u32,
    _term_display_mode: u32,
    sort_frequency_dictionary: Option<String>,
    sort_frequency_dictionary_order: FindTermsSortOrder,
    _sticky_search_header: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyPopupWindowOptions(u8, u8, u8, u8, bool, bool, u32, u32);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyAudioOptionsV1 {
    enabled: bool,
    volume: u8,
    auto_play: bool,
    sources: Vec<AudioSourceOptions>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyScanningInputOptions(
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyScanningInput(String, String, (bool, bool, bool), LegacyScanningInputOptions);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyScanningOptions {
    _inputs: Vec<LegacyScanningInput>,
    _prevent_middle_mouse: (bool, bool, bool, bool),
    _touch_input_enabled: bool,
    _pointer_events_enabled: bool,
    _select_text: bool,
    alphanumeric: bool,
    _auto_hide_results: bool,
    _delay: u8,
    _hide_delay: u8,
    _length: u8,
    _deep_dom_scan: bool,
    _popup_nesting_max_depth: u8,
    _enable_popup_search: bool,
    _enable_on_popup_expressions: bool,
    _enable_on_search_page: bool,
    _enable_search_tags: bool,
    _layout_aware_scan: bool,
    _match_type_prefix: bool,
    _hide_popup_on_cursor_exit: bool,
    _hide_popup_on_cursor_exit_delay: u8,
    _normalize_css_zoom: bool,
    _scan_alt_text: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyParsingOptions(bool, bool, Option<String>, bool, u32);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacySentenceParsingOptions(u16, u32, Vec<(bool, String, Option<String>, bool, bool)>);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyInputsOptions(Vec<(String, String, Option<String>, Vec<u32>, Vec<u32>, bool)>);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyProfileConditionGroup(Vec<(u32, String, String)>);

#[cfg(not(feature = "anki"))]
mod anki_wire {
    use indexmap::IndexMap;
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    pub(super) struct LegacyGlobalAnkiOptions {
        note_models_map: (
            IndexMap<String, (String, Vec<String>, IndexMap<String, (String, String)>, (String, bool))>,
            usize,
        ),
        decks_map: (IndexMap<String, Option<(i64, String)>>, usize),
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    pub(super) struct LegacyAnkiFields {
        fields: Vec<LegacyAnkiTermFieldType>,
        selected_model: usize,
        selected_deck: usize,
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub(super) enum LegacyAnkiTermFieldType {
        Term(String),
        Reading(String),
        Sentence(String),
        Definition(String),
        TermAudio(String),
        SentenceAudio(String),
        Image(String),
        Frequency(String),
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    pub(super) struct LegacyAnkiOptions {
        enable: bool,
        server: String,
        tags: Vec<String>,
        screenshot: (u32, u8),
        global_anki_options: crate::Ptr<LegacyGlobalAnkiOptions>,
        anki_fields: Option<LegacyAnkiFields>,
        duplicate_scope: u32,
        duplicate_scope_check_all_models: bool,
        duplicate_behavior: u32,
        check_for_duplicates: bool,
        field_templates: Vec<String>,
        suspend_new_cards: bool,
        display_tags: u32,
        note_gui_mode: u32,
        api_key: String,
        download_timeout: u32,
    }
}

#[cfg(feature = "anki")]
use crate::settings::core::{AnkiOptions as LegacyAnkiOptions, GlobalAnkiOptions as LegacyGlobalAnkiOptions};
#[cfg(not(feature = "anki"))]
use anki_wire::{LegacyAnkiOptions, LegacyGlobalAnkiOptions};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyProfileOptionsV1 {
    general: LegacyGeneralOptions,
    popup_window: LegacyPopupWindowOptions,
    audio: LegacyAudioOptionsV1,
    scanning: LegacyScanningOptions,
    translation: TranslationOptions,
    dictionaries: IndexMap<String, DictionaryOptions>,
    parsing: LegacyParsingOptions,
    anki: LegacyAnkiOptions,
    sentence_parsing: LegacySentenceParsingOptions,
    inputs: LegacyInputsOptions,
    clipboard: (bool, bool, bool, u16),
    accessibility: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyProfileV1 {
    name: String,
    condition_groups: Vec<LegacyProfileConditionGroup>,
    options: LegacyProfileOptionsV1,
}

#[native_model(id = 20, version = 1, with = native_model::postcard_1_0::PostCard)]
#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyOptionsV1 {
    id: String,
    version: String,
    profiles: IndexMap<String, Ptr<LegacyProfileV1>>,
    current_profile: usize,
    global: GlobalOptions,
    anki: Ptr<LegacyGlobalAnkiOptions>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyProfileOptionsV2 {
    general: LegacyGeneralOptions,
    popup_window: LegacyPopupWindowOptions,
    audio: AudioOptions,
    scanning: LegacyScanningOptions,
    translation: TranslationOptions,
    dictionaries: IndexMap<String, DictionaryOptions>,
    parsing: LegacyParsingOptions,
    anki: LegacyAnkiOptions,
    sentence_parsing: LegacySentenceParsingOptions,
    inputs: LegacyInputsOptions,
    clipboard: (bool, bool, bool, u16),
    accessibility: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyProfileV2 {
    name: String,
    condition_groups: Vec<LegacyProfileConditionGroup>,
    options: LegacyProfileOptionsV2,
}

#[native_model(
    id = 20,
    version = 2,
    from = LegacyOptionsV1,
    with = native_model::postcard_1_0::PostCard
)]
#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyOptionsV2 {
    id: String,
    version: String,
    profiles: IndexMap<String, Ptr<LegacyProfileV2>>,
    current_profile: usize,
    global: GlobalOptions,
    anki: Ptr<LegacyGlobalAnkiOptions>,
}

impl From<LegacyOptionsV1> for LegacyOptionsV2 {
    fn from(v1: LegacyOptionsV1) -> Self {
        let profiles = v1
            .profiles
            .into_iter()
            .map(|(k, ptr)| {
                let p1 = ptr.read_arc().clone();
                let upgraded_audio = if !p1.options.audio.enabled
                    && p1.options.audio.volume == 0
                    && !p1.options.audio.auto_play
                    && p1.options.audio.sources.is_empty()
                {
                    AudioOptions::default()
                } else {
                    AudioOptions {
                        enabled: p1.options.audio.enabled,
                        volume: p1.options.audio.volume,
                        auto_play: p1.options.audio.auto_play,
                        fallback_sound_type: AudioFallbackSoundType::default(),
                        sources: p1.options.audio.sources,
                        enable_default_audio_sources: true,
                    }
                };
                let p2 = LegacyProfileV2 {
                    name: p1.name,
                    condition_groups: p1.condition_groups,
                    options: LegacyProfileOptionsV2 {
                        general: p1.options.general,
                        popup_window: p1.options.popup_window,
                        audio: upgraded_audio,
                        scanning: p1.options.scanning,
                        translation: p1.options.translation,
                        dictionaries: p1.options.dictionaries,
                        parsing: p1.options.parsing,
                        anki: p1.options.anki,
                        sentence_parsing: p1.options.sentence_parsing,
                        inputs: p1.options.inputs,
                        clipboard: p1.options.clipboard,
                        accessibility: p1.options.accessibility,
                    },
                };
                (k, Ptr::new(p2))
            })
            .collect();

        Self {
            id: v1.id,
            version: v1.version,
            profiles,
            current_profile: v1.current_profile,
            global: v1.global,
            anki: v1.anki,
        }
    }
}

impl From<LegacyOptionsV2> for LegacyOptionsV1 {
    fn from(v2: LegacyOptionsV2) -> Self {
        let profiles = v2
            .profiles
            .into_iter()
            .map(|(k, ptr)| {
                let p2 = ptr.read_arc().clone();
                let p1 = LegacyProfileV1 {
                    name: p2.name,
                    condition_groups: p2.condition_groups,
                    options: LegacyProfileOptionsV1 {
                        general: p2.options.general,
                        popup_window: p2.options.popup_window,
                        audio: LegacyAudioOptionsV1 {
                            enabled: p2.options.audio.enabled,
                            volume: p2.options.audio.volume,
                            auto_play: p2.options.audio.auto_play,
                            sources: p2.options.audio.sources,
                        },
                        scanning: p2.options.scanning,
                        translation: p2.options.translation,
                        dictionaries: p2.options.dictionaries,
                        parsing: p2.options.parsing,
                        anki: p2.options.anki,
                        sentence_parsing: p2.options.sentence_parsing,
                        inputs: p2.options.inputs,
                        clipboard: p2.options.clipboard,
                        accessibility: p2.options.accessibility,
                    },
                };
                (k, Ptr::new(p1))
            })
            .collect();

        Self {
            id: v2.id,
            version: v2.version,
            profiles,
            current_profile: v2.current_profile,
            global: v2.global,
            anki: v2.anki,
        }
    }
}

impl From<LegacyGeneralOptions> for GeneralOptions {
    fn from(old: LegacyGeneralOptions) -> Self {
        Self {
            enable: old.enable,
            language: old.language,
            result_output_mode: old.result_output_mode,
            prefix_wildcard_supported: old.prefix_wildcard_supported,
            debug_info: old.debug_info,
            max_results: old.max_results,
            main_dictionary: old.main_dictionary,
            sort_frequency_dictionary: old.sort_frequency_dictionary,
            sort_frequency_dictionary_order: old.sort_frequency_dictionary_order,
        }
    }
}

pub(super) fn decode_legacy_options(blob: Vec<u8>) -> Result<YomichanOptions, String> {
    let (legacy, _) = native_model::decode::<LegacyOptionsV2>(blob)
        .map_err(|e| format!("Failed to decode legacy settings blob: {e}"))?;

    #[cfg(feature = "anki")]
    let shared_anki = legacy.anki;
    #[cfg(not(feature = "anki"))]
    let shared_anki = serde_json::to_value(&legacy.anki)
        .map_err(|e| format!("Failed to preserve legacy anki settings: {e}"))?;

    let profiles = legacy
        .profiles
        .into_iter()
        .map(|(k, ptr)| {
            let p = ptr.read_arc().clone();
            #[cfg(feature = "anki")]
            let anki = {
                let mut a = p.options.anki;
                a.set_global_anki_options(shared_anki.clone());
                a
            };
            #[cfg(not(feature = "anki"))]
            let anki = serde_json::to_value(&p.options.anki).unwrap_or(serde_json::Value::Null);

            let profile = YomichanProfile {
                name: p.name,
                options: ProfileOptions {
                    general: p.options.general.into(),
                    audio: p.options.audio,
                    scanning: ScanningOptions {
                        alphanumeric: p.options.scanning.alphanumeric,
                    },
                    translation: p.options.translation,
                    dictionaries: p.options.dictionaries,
                    anki,
                },
            };
            Ok((k, Ptr::new(profile)))
        })
        .collect::<Result<IndexMap<_, _>, String>>()?;

    let mut opts = YomichanOptions::new();
    opts.set_id(legacy.id);
    opts.version = legacy.version;
    opts.profiles = profiles;
    opts.current_profile = legacy.current_profile;
    opts.global = legacy.global;
    #[cfg(feature = "anki")]
    {
        opts.anki = shared_anki;
    }
    #[cfg(not(feature = "anki"))]
    {
        opts.set_anki_json(shared_anki);
    }
    Ok(opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::core::AudioSourceType;

    #[test]
    fn decodes_legacy_v1_and_v2_postcard_blobs() {
        let legacy_anki = Ptr::new(LegacyGlobalAnkiOptions::default());
        let mut profiles_v1 = IndexMap::new();
        profiles_v1.insert(
            "Default".to_string(),
            Ptr::new(LegacyProfileV1 {
                name: "Default".to_string(),
                condition_groups: vec![],
                options: LegacyProfileOptionsV1 {
                    general: LegacyGeneralOptions {
                        enable: true,
                        language: "es".to_string(),
                        result_output_mode: FindTermsMode::Group,
                        prefix_wildcard_supported: false,
                        debug_info: false,
                        max_results: 10,
                        _show_advanced: false,
                        _font_family: String::new(),
                        _font_size: 14,
                        _line_height: String::new(),
                        _popup_display_mode: 0,
                        _popup_width: 0,
                        _popup_height: 0,
                        _popup_horizontal_offset: 0,
                        _popup_vertical_offset: 0,
                        _popup_horizontal_offset2: 0,
                        _popup_vertical_offset2: 0,
                        _popup_horizontal_text_position: 0,
                        _popup_vertical_text_position: 0,
                        _popup_scaling_factor: 0,
                        _popup_scale_relative_to_page_zoom: false,
                        _popup_scale_relative_to_visual_viewport: false,
                        _show_guide: false,
                        _enable_context_menu_scan_selected: false,
                        _compact_tags: false,
                        _compact_glossaries: false,
                        main_dictionary: "WTY".to_string(),
                        _popup_theme: 1,
                        _popup_outer_theme: 1,
                        _custom_popup_css: String::new(),
                        _custom_popup_outer_css: String::new(),
                        _enable_wanakana: false,
                        _show_pitch_accent_downstep_notation: false,
                        _show_pitch_accent_position_notation: false,
                        _show_pitch_accent_graph: false,
                        _show_iframe_popups_in_root_frame: false,
                        _use_secure_popup_frame_url: false,
                        _use_popup_shadow_dom: false,
                        _use_popup_window: false,
                        _popup_current_indicator_mode: 3,
                        _popup_action_bar_visibility: 0,
                        _popup_action_bar_location: 0,
                        _frequency_display_mode: 3,
                        _term_display_mode: 0,
                        sort_frequency_dictionary: Some("Freq".to_string()),
                        sort_frequency_dictionary_order: FindTermsSortOrder::Ascending,
                        _sticky_search_header: false,
                    },
                    popup_window: LegacyPopupWindowOptions(0, 0, 0, 0, false, false, 1, 0),
                    audio: LegacyAudioOptionsV1 {
                        enabled: false,
                        volume: 75,
                        auto_play: true,
                        sources: vec![AudioSourceOptions {
                            audio_source_type: AudioSourceType::LanguagePod101,
                            url: String::new(),
                            voice: String::new(),
                        }],
                    },
                    scanning: LegacyScanningOptions {
                        _inputs: vec![],
                        _prevent_middle_mouse: (false, false, false, false),
                        _touch_input_enabled: false,
                        _pointer_events_enabled: false,
                        _select_text: false,
                        alphanumeric: true,
                        _auto_hide_results: false,
                        _delay: 0,
                        _hide_delay: 0,
                        _length: 0,
                        _deep_dom_scan: false,
                        _popup_nesting_max_depth: 0,
                        _enable_popup_search: false,
                        _enable_on_popup_expressions: false,
                        _enable_on_search_page: false,
                        _enable_search_tags: false,
                        _layout_aware_scan: false,
                        _match_type_prefix: false,
                        _hide_popup_on_cursor_exit: false,
                        _hide_popup_on_cursor_exit_delay: 0,
                        _normalize_css_zoom: false,
                        _scan_alt_text: false,
                    },
                    translation: TranslationOptions::default(),
                    dictionaries: IndexMap::from([(
                        "WTY".to_string(),
                        DictionaryOptions::new("WTY".to_string()),
                    )]),
                    parsing: LegacyParsingOptions(false, false, None, false, 0),
                    anki: LegacyAnkiOptions::default(),
                    sentence_parsing: LegacySentenceParsingOptions(0, 0, vec![]),
                    inputs: LegacyInputsOptions(vec![]),
                    clipboard: (false, false, false, 0),
                    accessibility: false,
                },
            }),
        );

        let v1 = LegacyOptionsV1 {
            id: "global_user_options".to_string(),
            version: "0.0.14".to_string(),
            profiles: profiles_v1,
            current_profile: 0,
            global: GlobalOptions::default(),
            anki: legacy_anki,
        };

        let bytes = native_model::encode(&v1).expect("encode legacy v1");
        let decoded = YomichanOptions::decode_settings_blob(&bytes).expect("decode legacy v1");
        let prof = decoded.get_current_profile().unwrap();
        let prof = prof.read();
        assert_eq!(prof.options.general.language, "es");
        assert_eq!(prof.options.general.main_dictionary, "WTY");
        assert!(prof.options.scanning.alphanumeric);
        assert_eq!(prof.options.audio.volume, 75);
        assert!(prof.options.audio.auto_play);
        assert!(prof.options.audio.enable_default_audio_sources);
        assert!(prof.dictionaries().contains_key("WTY"));
    }
}
