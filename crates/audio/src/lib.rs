//! Synchronous, stateless term audio resolution and downloading matching Yomitan's audio contracts.
//!
//! Supported sources:
//! - [`AudioSource::LinguaLibre`] (multi-language Wikimedia Commons pronunciation lookup)
//! - [`AudioSource::LanguagePod101`] (multi-language `dictionary_post` lookup for 34 languages)
//! - [`AudioSource::Wiktionary`] (multi-language Wikimedia Commons Wiktionary `.ogg` lookup)
//! - [`AudioSource::Custom`] (direct URL template with `{term}`, `{reading}`, `{language}`)
//! - [`AudioSource::CustomJson`] (JSON `audioSourceList` endpoint with optional strict/lenient schema mode)
//!
//! ## Example
//!
//! ```rust,no_run
//! use yomichanrs_audio::{AudioClient, AudioRequest, AudioSource};
//!
//! let client = AudioClient::new()?;
//! let req = AudioRequest::new("食べる", "たべる", "ja");
//! let sources = vec![
//!     AudioSource::CustomJson {
//!         url: "http://127.0.0.1:5050/?term={term}&reading={reading}".to_string(),
//!     },
//!     AudioSource::LanguagePod101,
//! ];
//!
//! let audio = client.download_first(&sources, &req)?;
//! println!("Downloaded {} bytes ({})", audio.data.len(), audio.suggested_filename());
//! # Ok::<(), yomichanrs_audio::AudioError>(())
//! ```

pub mod client;
pub mod error;
pub mod language_pod_101;
pub mod media;
pub mod template;
pub mod types;
pub mod wikimedia;

pub use client::{AudioClient, AudioClientConfig, AudioQueryOptions, effective_sources};
pub use error::{AudioError, AudioResult};
pub use media::{extension_from_content_type, extension_or_default, sanitize_anki_filename};
pub use template::expand_url_template;
pub use types::{AudioRequest, AudioSource, DownloadedAudio, ResolvedAudio, SourceResolution};
