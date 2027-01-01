# [yomichanrs_audio](https://crates.io/crates/yomichanrs_audio) [![Crates.io](https://img.shields.io/crates/v/yomichanrs_audio.svg)](https://crates.io/crates/yomichanrs_audio)

Synchronous, stateless term audio resolution and downloading matching [Yomitan](https://github.com/yomidevs/yomitan)'s remote audio source contracts.

## Supported Sources

- `AudioSource::LinguaLibre` — multi-language Lingua Libre pronunciation lookup via Wikimedia Commons.
- `AudioSource::LanguagePod101` — multi-language LanguagePod101 / LanguageClass101 lookup across 34 languages.
- `AudioSource::Wiktionary` — multi-language Wiktionary `.ogg` lookup via Wikimedia Commons.
- `AudioSource::Custom { url }` — direct URL template supporting `{term}`, `{reading}`, and `{language}`.
- `AudioSource::CustomJson { url }` — JSON `audioSourceList` endpoint with strict or lenient schema validation.

## Quick Start

```rust,no_run
use yomichanrs_audio::{AudioClient, AudioQueryOptions, AudioRequest, AudioSource};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = AudioClient::new()?;
    let req = AudioRequest::new("食べる", "たべる", "ja");
    let sources = vec![
        AudioSource::CustomJson {
            url: "http://127.0.0.1:5050/?term={term}&reading={reading}".to_string(),
        },
        AudioSource::LanguagePod101,
    ];

    // Resolve all candidate entries per source (captures per-source errors without aborting)
    let resolutions = client.resolve_all(&sources, &req);
    for res in &resolutions {
        println!("{}: {} candidate(s)", res.source.display_name(), res.entries.len());
    }

    // Download the first valid audio clip (or customize with AudioQueryOptions)
    let audio = client.download_first(&sources, &req)?;
    println!("Downloaded {} bytes ({})", audio.data.len(), audio.suggested_filename());

    let _custom = client.download_first_with_options(
        &sources,
        &req,
        &AudioQueryOptions {
            enable_default_sources: false,
            preferred_audio_index: Some(0),
        },
    )?;

    Ok(())
}
```

## License

`GPL-3.0-or-later`
