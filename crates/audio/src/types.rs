use serde::{Deserialize, Serialize};

use crate::media::sanitize_anki_filename;

/// Supported remote term audio sources matching Yomitan's audio source contracts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum AudioSource {
    /// Multi-language Lingua Libre pronunciation lookup via Wikimedia Commons.
    LinguaLibre,
    /// Multi-language LanguagePod101 / LanguageClass101 HTML dictionary lookup.
    LanguagePod101,
    /// Multi-language Wiktionary pronunciation lookup via Wikimedia Commons.
    Wiktionary,
    /// Direct audio URL template (`{term}`, `{reading}`, `{language}`).
    Custom { url: String },
    /// JSON endpoint returning Yomitan's `audioSourceList` schema.
    CustomJson { url: String },
}

impl AudioSource {
    /// Returns a human-readable label matching Yomitan's audio source names.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::LinguaLibre => "Lingua Libre",
            Self::LanguagePod101 => "LanguagePod101",
            Self::Wiktionary => "Wiktionary",
            Self::Custom { .. } => "Custom URL",
            Self::CustomJson { .. } => "Custom URL (JSON)",
        }
    }
}

/// Input parameters for resolving or downloading term audio.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AudioRequest {
    pub term: String,
    pub reading: String,
    pub language: String,
}

impl AudioRequest {
    /// Creates a new [`AudioRequest`] with explicit term, reading, and language.
    pub fn new(
        term: impl Into<String>,
        reading: impl Into<String>,
        language: impl Into<String>,
    ) -> Self {
        Self {
            term: term.into(),
            reading: reading.into(),
            language: language.into(),
        }
    }

    /// Creates a new [`AudioRequest`] where the reading is empty.
    pub fn term_only(term: impl Into<String>, language: impl Into<String>) -> Self {
        Self {
            term: term.into(),
            reading: String::new(),
            language: language.into(),
        }
    }
}

/// A candidate audio URL resolved from an [`AudioSource`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedAudio {
    pub url: String,
    pub name: Option<String>,
    pub source: AudioSource,
    /// Extra JSON fields preserved when `strict_custom_json` is `false`.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Resolution output for a single [`AudioSource`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceResolution {
    pub source: AudioSource,
    pub entries: Vec<ResolvedAudio>,
    pub error: Option<String>,
}

/// Downloaded audio bytes and associated metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedAudio {
    pub term: String,
    pub reading: String,
    pub language: String,
    pub data: Vec<u8>,
    pub content_type: Option<String>,
    pub extension: String,
    pub url: String,
    pub name: Option<String>,
    pub source: AudioSource,
}

impl DownloadedAudio {
    /// Builds a sanitized Anki-safe filename such as `yomichan_audio_<term>_<reading>.mp3`.
    pub fn suggested_filename(&self) -> String {
        let ext = if self.extension.starts_with('.') {
            self.extension.clone()
        } else if self.extension.is_empty() {
            ".mp3".to_string()
        } else {
            format!(".{}", self.extension)
        };

        let term_part = sanitize_anki_filename(&self.term);
        let reading_part = sanitize_anki_filename(&self.reading);

        let stem = if !reading_part.is_empty() && reading_part != term_part {
            if term_part.is_empty() {
                format!("yomichan_audio_{reading_part}")
            } else {
                format!("yomichan_audio_{term_part}_{reading_part}")
            }
        } else if !term_part.is_empty() {
            format!("yomichan_audio_{term_part}")
        } else {
            "yomichan_audio".to_string()
        };

        sanitize_anki_filename(&format!("{stem}{ext}"))
    }
}
