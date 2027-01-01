use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use url::Url;

use crate::error::{AudioError, AudioResult};
use crate::language_pod_101::{fetch_url_for_language, parse_dictionary_html};
use crate::media::extension_or_default;
use crate::template::expand_url_template;
use crate::types::{AudioRequest, AudioSource, DownloadedAudio, ResolvedAudio, SourceResolution};
use crate::wikimedia::{DEFAULT_WIKIMEDIA_API_URL, resolve_lingua_libre, resolve_wiktionary};

/// Default `User-Agent` header sent by [`AudioClient`] so upstream CDNs and Wikimedia Commons
/// do not reject requests with HTTP 403.
pub const DEFAULT_USER_AGENT: &str = concat!(
    "yomichanrs_audio/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/aramrw/yomichan_rs)"
);

/// Configuration for [`AudioClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioClientConfig {
    /// Request timeout for metadata and audio downloads. Defaults to 10 seconds.
    pub timeout: Duration,
    /// When `true` (default), enforces Yomitan's strict `custom-audio-list-schema.json`
    /// (`"additionalProperties": false`) and rejects extra JSON fields.
    /// When `false`, extra root fields are ignored and extra per-item fields are captured in [`ResolvedAudio::extra`].
    pub strict_custom_json: bool,
    /// Optional `User-Agent` header sent on HTTP requests. Defaults to [`DEFAULT_USER_AGENT`].
    pub user_agent: Option<String>,
    /// Base URL for Wikimedia Commons API queries (used by `LinguaLibre` and `Wiktionary`).
    /// Defaults to `https://commons.wikimedia.org/w/api.php`.
    pub wikimedia_api_url: String,
}

impl Default for AudioClientConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            strict_custom_json: true,
            user_agent: Some(DEFAULT_USER_AGENT.to_string()),
            wikimedia_api_url: DEFAULT_WIKIMEDIA_API_URL.to_string(),
        }
    }
}

/// Options controlling [`AudioClient::resolve_all_with_options`] and
/// [`AudioClient::download_first_with_options`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioQueryOptions {
    /// When `true` (default), appends Yomitan's default built-in fallback sources
    /// (`LanguagePod101`, `LinguaLibre`, `Wiktionary`) if not already listed.
    pub enable_default_sources: bool,
    /// When `Some(idx)`, only candidate index `idx` within each source's resolved list is tried.
    pub preferred_audio_index: Option<usize>,
}

impl Default for AudioQueryOptions {
    fn default() -> Self {
        Self {
            enable_default_sources: true,
            preferred_audio_index: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictCustomAudioList {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "audioSources")]
    audio_sources: Vec<StrictCustomAudioSource>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictCustomAudioSource {
    url: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct LenientCustomAudioList {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "audioSources")]
    audio_sources: Vec<LenientCustomAudioSource>,
}

#[derive(Deserialize)]
struct LenientCustomAudioSource {
    url: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

/// Synchronous, stateless client for resolving and downloading term audio from Yomitan-compatible sources.
#[derive(Clone, Debug)]
pub struct AudioClient {
    http: Client,
    config: AudioClientConfig,
}

impl AudioClient {
    /// Creates an [`AudioClient`] with [`AudioClientConfig::default()`].
    pub fn new() -> AudioResult<Self> {
        Self::with_config(AudioClientConfig::default())
    }

    /// Creates an [`AudioClient`] with the provided [`AudioClientConfig`].
    pub fn with_config(config: AudioClientConfig) -> AudioResult<Self> {
        let mut builder = Client::builder().timeout(config.timeout);
        if let Some(ref ua) = config.user_agent {
            builder = builder.user_agent(ua);
        }
        let http = builder.build()?;
        Ok(Self { http, config })
    }

    /// Creates an [`AudioClient`] wrapping a caller-provided [`reqwest::blocking::Client`].
    pub fn with_http_client(http: Client, config: AudioClientConfig) -> Self {
        Self { http, config }
    }

    /// Returns a reference to the active [`AudioClientConfig`].
    pub fn config(&self) -> &AudioClientConfig {
        &self.config
    }

    /// Resolves candidate audio entries from a single [`AudioSource`].
    pub fn resolve_source(
        &self,
        source: &AudioSource,
        request: &AudioRequest,
    ) -> AudioResult<Vec<ResolvedAudio>> {
        match source {
            AudioSource::Custom { url } => {
                let resolved = expand_url_template(url, request)?;
                Ok(vec![ResolvedAudio {
                    url: resolved.to_string(),
                    name: None,
                    source: source.clone(),
                    extra: Default::default(),
                }])
            }
            AudioSource::CustomJson { url } => {
                let endpoint = expand_url_template(url, request)?;
                let response = self.http.get(endpoint.clone()).send()?;
                let status = response.status();
                if !status.is_success() {
                    return Err(AudioError::HttpStatus {
                        url: endpoint.to_string(),
                        status: status.as_u16(),
                    });
                }
                let final_url = response.url().clone();
                let body = response.bytes()?;
                self.parse_custom_json_bytes(&body, source, &final_url)
            }
            AudioSource::LanguagePod101 => {
                let (endpoint, is_japanese) = fetch_url_for_language(&request.language)?;
                let form = [
                    ("post", "dictionary_reference"),
                    ("match_type", "exact"),
                    ("search_query", request.term.as_str()),
                    ("vulgar", "true"),
                ];
                let response = self.http.post(endpoint.clone()).form(&form).send()?;
                let status = response.status();
                if !status.is_success() {
                    return Err(AudioError::HttpStatus {
                        url: endpoint.to_string(),
                        status: status.as_u16(),
                    });
                }
                let final_url = response.url().clone();
                let html = response.text()?;
                Ok(parse_dictionary_html(&html, &final_url, request, is_japanese))
            }
            AudioSource::LinguaLibre => {
                resolve_lingua_libre(&self.http, &self.config.wikimedia_api_url, request)
            }
            AudioSource::Wiktionary => {
                resolve_wiktionary(&self.http, &self.config.wikimedia_api_url, request)
            }
        }
    }

    /// Resolves candidate audio entries across all configured sources using
    /// [`AudioQueryOptions::default()`], recording per-source errors without aborting
    /// subsequent sources.
    pub fn resolve_all(
        &self,
        sources: &[AudioSource],
        request: &AudioRequest,
    ) -> Vec<SourceResolution> {
        self.resolve_all_with_options(sources, request, &AudioQueryOptions::default())
    }

    /// Resolves candidate audio entries across all configured sources with explicit
    /// [`AudioQueryOptions`], recording per-source errors without aborting subsequent sources.
    pub fn resolve_all_with_options(
        &self,
        sources: &[AudioSource],
        request: &AudioRequest,
        options: &AudioQueryOptions,
    ) -> Vec<SourceResolution> {
        let effective = effective_sources(sources, options.enable_default_sources);
        effective
            .into_iter()
            .map(|source| match self.resolve_source(&source, request) {
                Ok(entries) => SourceResolution {
                    source,
                    entries,
                    error: None,
                },
                Err(err) => SourceResolution {
                    source,
                    entries: Vec::new(),
                    error: Some(err.to_string()),
                },
            })
            .collect()
    }

    /// Downloads the audio bytes for a specific [`ResolvedAudio`] candidate.
    pub fn download(
        &self,
        candidate: &ResolvedAudio,
        request: &AudioRequest,
    ) -> AudioResult<DownloadedAudio> {
        let parsed_url = Url::parse(&candidate.url).map_err(|source| AudioError::InvalidUrl {
            url: candidate.url.clone(),
            source,
        })?;
        let response = self.http.get(parsed_url).send()?;
        let status = response.status();
        if !status.is_success() {
            return Err(AudioError::HttpStatus {
                url: candidate.url.clone(),
                status: status.as_u16(),
            });
        }

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let extension = extension_or_default(content_type.as_deref()).to_string();
        let data = response.bytes()?.to_vec();
        if data.is_empty() {
            return Err(AudioError::EmptyAudio {
                url: candidate.url.clone(),
            });
        }

        Ok(DownloadedAudio {
            term: request.term.clone(),
            reading: request.reading.clone(),
            language: request.language.clone(),
            data,
            content_type,
            extension,
            url: candidate.url.clone(),
            name: candidate.name.clone(),
            source: candidate.source.clone(),
        })
    }

    /// Iterates `sources` (plus default fallback sources `LanguagePod101`, `LinguaLibre`,
    /// and `Wiktionary`) using [`AudioQueryOptions::default()`], returning the first valid
    /// [`DownloadedAudio`].
    pub fn download_first(
        &self,
        sources: &[AudioSource],
        request: &AudioRequest,
    ) -> AudioResult<DownloadedAudio> {
        self.download_first_with_options(sources, request, &AudioQueryOptions::default())
    }

    /// Iterates `sources` (plus default fallback sources `LanguagePod101`, `LinguaLibre`,
    /// and `Wiktionary` when `options.enable_default_sources` is `true`), returning the first
    /// valid [`DownloadedAudio`].
    ///
    /// When `options.preferred_audio_index` is `Some(idx)`, only candidate index `idx` within each
    /// source's resolved list is tried (matching Yomitan's `downloadTermAudio`).
    pub fn download_first_with_options(
        &self,
        sources: &[AudioSource],
        request: &AudioRequest,
        options: &AudioQueryOptions,
    ) -> AudioResult<DownloadedAudio> {
        let effective = effective_sources(sources, options.enable_default_sources);
        let mut errors = Vec::new();

        for source in effective {
            let candidates = match self.resolve_source(&source, request) {
                Ok(list) => list,
                Err(err) => {
                    errors.push(err.to_string());
                    continue;
                }
            };

            let slice: &[ResolvedAudio] = match options.preferred_audio_index {
                Some(idx) => match candidates.get(idx) {
                    Some(entry) => std::slice::from_ref(entry),
                    None => &[],
                },
                None => &candidates,
            };

            for candidate in slice {
                match self.download(candidate, request) {
                    Ok(audio) => return Ok(audio),
                    Err(err) => errors.push(err.to_string()),
                }
            }
        }

        Err(AudioError::NoAudioFound { errors })
    }

    fn parse_custom_json_bytes(
        &self,
        bytes: &[u8],
        source: &AudioSource,
        response_url: &Url,
    ) -> AudioResult<Vec<ResolvedAudio>> {
        let url_str = response_url.to_string();

        if self.config.strict_custom_json {
            let parsed: StrictCustomAudioList =
                serde_json::from_slice(bytes).map_err(|e| AudioError::InvalidCustomJson {
                    url: url_str.clone(),
                    message: e.to_string(),
                })?;
            if parsed.kind != "audioSourceList" {
                return Err(AudioError::InvalidCustomJson {
                    url: url_str,
                    message: format!(
                        "expected type 'audioSourceList', got '{}'",
                        parsed.kind
                    ),
                });
            }
            parsed
                .audio_sources
                .into_iter()
                .map(|entry| {
                    let resolved = resolve_custom_entry_url(&entry.url, response_url)?;
                    Ok(ResolvedAudio {
                        url: resolved.to_string(),
                        name: entry.name,
                        source: source.clone(),
                        extra: Default::default(),
                    })
                })
                .collect()
        } else {
            let parsed: LenientCustomAudioList =
                serde_json::from_slice(bytes).map_err(|e| AudioError::InvalidCustomJson {
                    url: url_str.clone(),
                    message: e.to_string(),
                })?;
            if parsed.kind != "audioSourceList" {
                return Err(AudioError::InvalidCustomJson {
                    url: url_str,
                    message: format!(
                        "expected type 'audioSourceList', got '{}'",
                        parsed.kind
                    ),
                });
            }
            parsed
                .audio_sources
                .into_iter()
                .map(|entry| {
                    let resolved = resolve_custom_entry_url(&entry.url, response_url)?;
                    Ok(ResolvedAudio {
                        url: resolved.to_string(),
                        name: entry.name,
                        source: source.clone(),
                        extra: entry.extra,
                    })
                })
                .collect()
        }
    }
}

fn resolve_custom_entry_url(raw: &str, response_url: &Url) -> AudioResult<Url> {
    Url::parse(raw)
        .or_else(|_| response_url.join(raw))
        .map_err(|source| AudioError::InvalidUrl {
            url: raw.to_string(),
            source,
        })
}

/// Returns `sources` with built-in default fallback sources (`LanguagePod101`, `LinguaLibre`,
/// `Wiktionary`) appended without duplicates when `enable_default_sources` is `true`.
pub fn effective_sources(sources: &[AudioSource], enable_default_sources: bool) -> Vec<AudioSource> {
    let mut effective = sources.to_vec();
    if enable_default_sources {
        for default_src in [
            AudioSource::LanguagePod101,
            AudioSource::LinguaLibre,
            AudioSource::Wiktionary,
        ] {
            if !effective.iter().any(|s| s == &default_src) {
                effective.push(default_src);
            }
        }
    }
    effective
}
