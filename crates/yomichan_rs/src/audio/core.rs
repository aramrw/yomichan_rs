use crate::settings::core::{AudioOptions, AudioSourceOptions, AudioSourceType};
use yomichanrs_audio::{
    AudioClient, AudioQueryOptions, AudioRequest, AudioResult, AudioSource, DownloadedAudio,
    SourceResolution, effective_sources,
};

/// Converts a single [`AudioSourceOptions`] entry into a [`yomichanrs_audio::AudioSource`].
///
/// Returns `None` for source variants not handled by `yomichanrs_audio` (such as `Jpod101`,
/// `Jisho`, and `TextToSpeech*`).
pub fn audio_source_from_options(opts: &AudioSourceOptions) -> Option<AudioSource> {
    match opts.audio_source_type {
        AudioSourceType::LinguaLibre => Some(AudioSource::LinguaLibre),
        AudioSourceType::LanguagePod101 => Some(AudioSource::LanguagePod101),
        AudioSourceType::Wiktionary => Some(AudioSource::Wiktionary),
        AudioSourceType::Custom => Some(AudioSource::Custom {
            url: opts.url.clone(),
        }),
        AudioSourceType::CustomJson => Some(AudioSource::CustomJson {
            url: opts.url.clone(),
        }),
        AudioSourceType::Jpod101
        | AudioSourceType::Jisho
        | AudioSourceType::TextToSpeech
        | AudioSourceType::TextToSpeechReading => None,
    }
}

/// Converts a profile's [`AudioOptions`] source list into [`AudioSource`]s, skipping unsupported variants.
pub fn audio_sources_from_profile(opts: &AudioOptions) -> Vec<AudioSource> {
    opts.sources
        .iter()
        .filter_map(audio_source_from_options)
        .collect()
}

/// Returns the effective ordered list of [`AudioSource`]s for `opts`, appending default
/// built-in sources (`LanguagePod101`, `LinguaLibre`, `Wiktionary`) when enabled.
pub fn effective_audio_sources_from_profile(opts: &AudioOptions) -> Vec<AudioSource> {
    let configured = audio_sources_from_profile(opts);
    effective_sources(&configured, opts.enable_default_audio_sources)
}

/// Resolves all candidate term audio entries for the given [`AudioOptions`] and `language`.
pub fn resolve_audio_with_options(
    client: &AudioClient,
    opts: &AudioOptions,
    language: &str,
    term: &str,
    reading: &str,
) -> Vec<SourceResolution> {
    let sources = audio_sources_from_profile(opts);
    let request = AudioRequest::new(term, reading, language);
    let query_opts = AudioQueryOptions {
        enable_default_sources: opts.enable_default_audio_sources,
        preferred_audio_index: None,
    };
    client.resolve_all_with_options(&sources, &request, &query_opts)
}

/// Downloads the first valid term audio for the given [`AudioOptions`] and `language`.
pub fn download_audio_with_options(
    client: &AudioClient,
    opts: &AudioOptions,
    language: &str,
    term: &str,
    reading: &str,
    preferred_audio_index: Option<usize>,
) -> AudioResult<DownloadedAudio> {
    let sources = audio_sources_from_profile(opts);
    let request = AudioRequest::new(term, reading, language);
    let query_opts = AudioQueryOptions {
        enable_default_sources: opts.enable_default_audio_sources,
        preferred_audio_index,
    };
    client.download_first_with_options(&sources, &request, &query_opts)
}

#[cfg(feature = "anki")]
impl From<DownloadedAudio> for crate::anki::InMemoryMedia {
    fn from(audio: DownloadedAudio) -> Self {
        Self {
            filename: audio.suggested_filename(),
            data: audio.data,
        }
    }
}

#[cfg(feature = "anki")]
impl From<DownloadedAudio> for crate::anki::MediaInput {
    fn from(audio: DownloadedAudio) -> Self {
        Self::Bytes(audio.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn maps_supported_audio_source_options_and_skips_unsupported() {
        let opts = AudioOptions {
            sources: vec![
                AudioSourceOptions {
                    audio_source_type: AudioSourceType::Jpod101,
                    url: String::new(),
                    voice: String::new(),
                },
                AudioSourceOptions {
                    audio_source_type: AudioSourceType::CustomJson,
                    url: "http://127.0.0.1:5050/?term={term}".to_string(),
                    voice: String::new(),
                },
                AudioSourceOptions {
                    audio_source_type: AudioSourceType::Custom,
                    url: "http://example.com/{term}.mp3".to_string(),
                    voice: String::new(),
                },
                AudioSourceOptions {
                    audio_source_type: AudioSourceType::LinguaLibre,
                    url: String::new(),
                    voice: String::new(),
                },
                AudioSourceOptions {
                    audio_source_type: AudioSourceType::LanguagePod101,
                    url: String::new(),
                    voice: String::new(),
                },
                AudioSourceOptions {
                    audio_source_type: AudioSourceType::Wiktionary,
                    url: String::new(),
                    voice: String::new(),
                },
                AudioSourceOptions {
                    audio_source_type: AudioSourceType::Jisho,
                    url: String::new(),
                    voice: String::new(),
                },
            ],
            ..Default::default()
        };

        let mapped = audio_sources_from_profile(&opts);
        assert_eq!(
            mapped,
            vec![
                AudioSource::CustomJson {
                    url: "http://127.0.0.1:5050/?term={term}".to_string()
                },
                AudioSource::Custom {
                    url: "http://example.com/{term}.mp3".to_string()
                },
                AudioSource::LinguaLibre,
                AudioSource::LanguagePod101,
                AudioSource::Wiktionary,
            ]
        );
    }

    #[test]
    fn yomichan_profile_audio_resolve_and_download_integration() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("/");
                let (ct, body): (&str, Vec<u8>) = if path.starts_with("/list") {
                    (
                        "application/json",
                        br#"{"type":"audioSourceList","audioSources":[{"name":"Speaker1","url":"/clip.mp3"}]}"#.to_vec(),
                    )
                } else {
                    ("audio/mpeg", b"YCD_AUDIO_BYTES".to_vec())
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(&body);
            }
        });

        let base = std::env::temp_dir().join(format!("yomichan_audio_int_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let db_path = base.join("audio_test.ycd");
        let ycd = crate::Yomichan::new(&db_path).unwrap();
        ycd.with_profile_mut(|p| {
            p.set_language("ja");
            p.options.audio.enable_default_audio_sources = false;
            p.options.audio.sources = vec![AudioSourceOptions {
                audio_source_type: AudioSourceType::CustomJson,
                url: format!("{base_url}/list?term={{term}}"),
                voice: String::new(),
            }];
        })
        .unwrap();

        let resolutions = ycd.resolve_term_audio("猫", "ねこ").unwrap();
        assert_eq!(resolutions.len(), 1);
        assert_eq!(resolutions[0].entries.len(), 1);
        assert_eq!(resolutions[0].entries[0].name.as_deref(), Some("Speaker1"));

        let downloaded = ycd.download_term_audio("猫", "ねこ", None).unwrap();
        assert_eq!(downloaded.data, b"YCD_AUDIO_BYTES");
        assert_eq!(downloaded.suggested_filename(), "yomichan_audio_猫_ねこ.mp3");

        #[cfg(feature = "anki")]
        {
            let media_input: crate::anki::MediaInput = downloaded.into();
            assert!(matches!(media_input, crate::anki::MediaInput::Bytes(_)));
        }

        let _ = server.join();
        let _ = std::fs::remove_dir_all(&base);
    }
}
