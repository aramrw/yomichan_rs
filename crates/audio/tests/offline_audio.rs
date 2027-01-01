use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

use url::Url;
use yomichanrs_audio::language_pod_101::{fetch_url_for_language, parse_dictionary_html};
use yomichanrs_audio::{
    expand_url_template, extension_from_content_type, extension_or_default,
    sanitize_anki_filename, AudioClient, AudioClientConfig, AudioError, AudioQueryOptions,
    AudioRequest, AudioSource, DownloadedAudio, ResolvedAudio,
};

struct MockResponse {
    status_line: String,
    content_type: String,
    body: Vec<u8>,
}

impl MockResponse {
    fn ok(content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status_line: "200 OK".to_string(),
            content_type: content_type.to_string(),
            body: body.into(),
        }
    }

    fn status(status_line: &str, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status_line: status_line.to_string(),
            content_type: content_type.to_string(),
            body: body.into(),
        }
    }
}

fn spawn_mock_server(
    handler: impl Fn(&str) -> MockResponse + Send + 'static,
    max_requests: usize,
) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        let mut captured_paths = Vec::new();
        for _ in 0..max_requests {
            let (mut stream, _) = listener.accept().expect("accept connection");
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();

            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req_text = String::from_utf8_lossy(&buf[..n]);
            let first_line = req_text.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("/").to_string();
            captured_paths.push(path.clone());

            let resp = handler(&path);
            let header = format!(
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                resp.status_line,
                resp.content_type,
                resp.body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&resp.body);
            let _ = stream.flush();
        }
        captured_paths
    });

    (base_url, handle)
}

#[test]
fn template_expansion_matches_yomitan_and_url_encodes_properly() {
    let req = AudioRequest::new("食べる", "たべる", "ja");
    let url = expand_url_template(
        "http://127.0.0.1:5050/?term={term}&reading={reading}&lang={language}&keep={unknown}",
        &req,
    )
    .unwrap();
    assert_eq!(
        url.as_str(),
        "http://127.0.0.1:5050/?term=%E9%A3%9F%E3%81%B9%E3%82%8B&reading=%E3%81%9F%E3%81%B9%E3%82%8B&lang=ja&keep={unknown}"
    );

    let space_req = AudioRequest::new("wake up", "", "en");
    let space_url =
        expand_url_template("http://127.0.0.1:5050/audio/{term}?lang={language}", &space_req)
            .unwrap();
    assert_eq!(
        space_url.as_str(),
        "http://127.0.0.1:5050/audio/wake%20up?lang=en"
    );

    let empty_err = expand_url_template("", &req).unwrap_err();
    assert!(matches!(empty_err, AudioError::InvalidUrl { .. }));
}

#[test]
fn content_type_extension_mapping_and_sanitization() {
    assert_eq!(extension_from_content_type("audio/mpeg"), Some(".mp3"));
    assert_eq!(
        extension_from_content_type("Audio/OGG; codecs=opus"),
        Some(".ogg")
    );
    assert_eq!(extension_from_content_type("audio/x-pn-wav"), Some(".wav"));
    assert_eq!(extension_from_content_type("audio/flac"), Some(".flac"));
    assert_eq!(extension_from_content_type("audio/webm"), Some(".webm"));
    assert_eq!(extension_from_content_type("audio/aac"), Some(".aac"));
    assert_eq!(extension_from_content_type("audio/mp4"), Some(".mp4"));
    assert_eq!(extension_from_content_type("application/octet-stream"), None);
    assert_eq!(extension_or_default(None), ".mp3");
    assert_eq!(extension_or_default(Some("text/plain")), ".mp3");
    assert_eq!(sanitize_anki_filename("  foo]/bar\\baz.mp3 "), "foobarbaz.mp3");
}

#[test]
fn custom_source_download_and_errors() {
    let (base, handle) = spawn_mock_server(
        |path| {
            if path.starts_with("/ok") {
                MockResponse::ok("audio/ogg; codecs=vorbis", b"OGGDATA".to_vec())
            } else if path.starts_with("/empty") {
                MockResponse::ok("audio/mpeg", Vec::new())
            } else {
                MockResponse::status("404 Not Found", "text/plain", b"nope".to_vec())
            }
        },
        3,
    );

    let client = AudioClient::new().unwrap();
    let req = AudioRequest::new("Haus", "", "de");

    let no_defaults = AudioQueryOptions {
        enable_default_sources: false,
        preferred_audio_index: None,
    };

    let ok_src = AudioSource::Custom {
        url: format!("{base}/ok?t={{term}}&l={{language}}"),
    };
    let downloaded = client
        .download_first_with_options(&[ok_src], &req, &no_defaults)
        .unwrap();
    assert_eq!(downloaded.data, b"OGGDATA");
    assert_eq!(downloaded.extension, ".ogg");
    assert_eq!(downloaded.suggested_filename(), "yomichan_audio_Haus.ogg");

    let empty_src = AudioSource::Custom {
        url: format!("{base}/empty"),
    };
    let err = client
        .download_first_with_options(&[empty_src], &req, &no_defaults)
        .unwrap_err();
    assert!(matches!(err, AudioError::NoAudioFound { .. }));

    let not_found_src = AudioSource::Custom {
        url: format!("{base}/missing"),
    };
    let err2 = client
        .download_first_with_options(&[not_found_src], &req, &no_defaults)
        .unwrap_err();
    assert!(matches!(err2, AudioError::NoAudioFound { .. }));

    let paths = handle.join().unwrap();
    assert_eq!(paths[0], "/ok?t=Haus&l=de");
}

#[test]
fn custom_json_strict_and_lenient_modes_and_preferred_index() {
    let (base, handle) = spawn_mock_server(
        move |path| {
            if path == "/valid" {
                MockResponse::ok(
                    "application/json",
                    r#"{"type":"audioSourceList","audioSources":[{"name":"Female","url":"/clip0.mp3"},{"url":"/clip1.wav"}]}"#,
                )
            } else if path == "/extra-field" {
                MockResponse::ok(
                    "application/json",
                    r#"{"type":"audioSourceList","meta":1,"audioSources":[{"name":"Male","url":"/clip0.mp3","pitch":"0"}]}"#,
                )
            } else if path == "/bad-type" {
                MockResponse::ok(
                    "application/json",
                    r#"{"type":"wrong","audioSources":[{"url":"/clip0.mp3"}]}"#,
                )
            } else if path == "/clip1.wav" {
                MockResponse::ok("audio/wav", b"RIFFWAV".to_vec())
            } else {
                MockResponse::ok("audio/mpeg", b"MP3BYTES".to_vec())
            }
        },
        7,
    );

    let req = AudioRequest::new("猫", "ねこ", "ja");

    let strict_client = AudioClient::new().unwrap();
    let valid_src = AudioSource::CustomJson {
        url: format!("{base}/valid"),
    };
    let list = strict_client.resolve_source(&valid_src, &req).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name.as_deref(), Some("Female"));
    assert_eq!(list[0].url, format!("{base}/clip0.mp3"));
    assert_eq!(list[1].name, None);
    assert_eq!(list[1].url, format!("{base}/clip1.wav"));

    // preferred_audio_index = Some(1) downloads second entry
    let dl1 = strict_client
        .download_first_with_options(
            &[valid_src.clone()],
            &req,
            &AudioQueryOptions {
                enable_default_sources: false,
                preferred_audio_index: Some(1),
            },
        )
        .unwrap();
    assert_eq!(dl1.data, b"RIFFWAV");
    assert_eq!(dl1.extension, ".wav");
    assert_eq!(dl1.suggested_filename(), "yomichan_audio_猫_ねこ.wav");

    // Out-of-bounds preferred_audio_index fails cleanly
    let oob_err = strict_client
        .download_first_with_options(
            &[valid_src],
            &req,
            &AudioQueryOptions {
                enable_default_sources: false,
                preferred_audio_index: Some(5),
            },
        )
        .unwrap_err();
    assert!(matches!(oob_err, AudioError::NoAudioFound { .. }));

    // Strict mode rejects extra root/item fields
    let extra_src = AudioSource::CustomJson {
        url: format!("{base}/extra-field"),
    };
    let strict_err = strict_client.resolve_source(&extra_src, &req).unwrap_err();
    assert!(matches!(strict_err, AudioError::InvalidCustomJson { .. }));

    // Lenient mode accepts extra fields and captures them in ResolvedAudio.extra
    let lenient_client = AudioClient::with_config(AudioClientConfig {
        strict_custom_json: false,
        ..Default::default()
    })
    .unwrap();
    let lenient_list = lenient_client.resolve_source(&extra_src, &req).unwrap();
    assert_eq!(lenient_list.len(), 1);
    assert_eq!(lenient_list[0].name.as_deref(), Some("Male"));
    assert_eq!(
        lenient_list[0].extra.get("pitch").and_then(|v| v.as_str()),
        Some("0")
    );

    // Wrong "type" rejected even in lenient mode
    let bad_type_src = AudioSource::CustomJson {
        url: format!("{base}/bad-type"),
    };
    let bad_type_err = lenient_client
        .resolve_source(&bad_type_src, &req)
        .unwrap_err();
    assert!(matches!(bad_type_err, AudioError::InvalidCustomJson { .. }));

    let _ = handle.join().unwrap();
}

#[test]
fn language_pod_101_all_34_languages_and_html_parsing() {
    let pod_langs = [
        ("af", "afrikaans"),
        ("ar", "arabic"),
        ("arz", "arabic"),
        ("Arabic (MSA)", "arabic"),
        ("bg", "bulgarian"),
        ("nl", "dutch"),
        ("tl", "filipino"),
        ("fil", "filipino"),
        ("fi", "finnish"),
        ("fr", "french"),
        ("de", "german"),
        ("el", "greek"),
        ("he", "hebrew"),
        ("hi", "hindi"),
        ("hu", "hungarian"),
        ("id", "indonesian"),
        ("it", "italian"),
        ("ja", "japanese"),
        ("fa", "persian"),
        ("pl", "polish"),
        ("pt", "portuguese"),
        ("ro", "romanian"),
        ("ru", "russian"),
        ("es", "spanish"),
        ("sw", "swahili"),
        ("sv", "swedish"),
        ("th", "thai"),
        ("ur", "urdu"),
        ("vi", "vietnamese"),
    ];
    for (lang, slug) in pod_langs {
        let (url, is_ja) = fetch_url_for_language(lang).unwrap();
        assert_eq!(
            url.as_str(),
            format!("https://www.{slug}pod101.com/learningcenter/reference/dictionary_post")
        );
        assert_eq!(is_ja, slug == "japanese");
    }

    let class_langs = [
        ("yue", "cantonese"),
        ("zh", "chinese"),
        ("cs", "czech"),
        ("da", "danish"),
        ("en", "english"),
        ("ko", "korean"),
        ("no", "norwegian"),
        ("tr", "turkish"),
    ];
    for (lang, slug) in class_langs {
        let (url, is_ja) = fetch_url_for_language(lang).unwrap();
        assert_eq!(
            url.as_str(),
            format!("https://www.{slug}class101.com/learningcenter/reference/dictionary_post")
        );
        assert!(!is_ja);
    }

    assert!(matches!(
        fetch_url_for_language("xx").unwrap_err(),
        AudioError::UnsupportedLanguage(_)
    ));

    // Japanese HTML validation: matching kana, mismatched kana, duplicate URL, missing <audio>
    let ja_html = r#"
    <html><body>
      <div class="dc-result-row extra">
        <span class="dc-vocab_kana">たべる</span>
        <audio><source src="/audio/taberu1.mp3"></audio>
      </div>
      <div class="dc-result-row">
        <span class="dc-vocab_kana">たべる</span>
        <audio><source src="/audio/taberu1.mp3"></audio>
      </div>
      <div class="dc-result-row">
        <span class="dc-vocab_kana">くう</span>
        <audio><source src="/audio/kuu.mp3"></audio>
      </div>
      <div class="dc-result-row">
        <span class="dc-vocab_kana">たべる</span>
      </div>
    </body></html>
    "#;
    let ja_base = Url::parse("https://www.japanesepod101.com/learningcenter/reference/dictionary_post").unwrap();
    let ja_req = AudioRequest::new("食べる", "たべる", "ja");
    let ja_entries = parse_dictionary_html(ja_html, &ja_base, &ja_req, true);
    assert_eq!(ja_entries.len(), 1);
    assert_eq!(ja_entries[0].url, "https://www.japanesepod101.com/audio/taberu1.mp3");

    // Non-Japanese HTML validation: exact .dc-vocab match
    let es_html = r#"
    <html><body>
      <div class="dc-result-row">
        <span class="dc-vocab">hablar</span>
        <audio><source src="https://cdn.example.com/hablar.mp3"></audio>
      </div>
      <div class="dc-result-row">
        <span class="dc-vocab">hablando</span>
        <audio><source src="https://cdn.example.com/hablando.mp3"></audio>
      </div>
    </body></html>
    "#;
    let es_base = Url::parse("https://www.spanishpod101.com/learningcenter/reference/dictionary_post").unwrap();
    let es_req = AudioRequest::term_only("hablar", "es");
    let es_entries = parse_dictionary_html(es_html, &es_base, &es_req, false);
    assert_eq!(es_entries.len(), 1);
    assert_eq!(es_entries[0].url, "https://cdn.example.com/hablar.mp3");
}

#[test]
fn fallback_and_resolve_all_and_serde_roundtrip() {
    let (base, handle) = spawn_mock_server(
        |path| {
            if path == "/fail" {
                MockResponse::status("500 Internal Server Error", "text/plain", b"err".to_vec())
            } else if path.starts_with("/w/api.php") {
                MockResponse::ok("application/json", r#"{"query":{"search":[]}}"#)
            } else {
                MockResponse::ok("audio/mpeg", b"FALLBACK_MP3".to_vec())
            }
        },
        4,
    );

    let client = AudioClient::with_config(AudioClientConfig {
        wikimedia_api_url: format!("{base}/w/api.php"),
        ..Default::default()
    })
    .unwrap();
    let req = AudioRequest::new("テスト", "テスト", "xx");
    let sources = vec![
        AudioSource::Custom {
            url: format!("{base}/fail"),
        },
        AudioSource::Custom {
            url: format!("{base}/good"),
        },
    ];

    let downloaded = client
        .download_first_with_options(
            &sources,
            &req,
            &AudioQueryOptions {
                enable_default_sources: false,
                preferred_audio_index: None,
            },
        )
        .unwrap();
    assert_eq!(downloaded.data, b"FALLBACK_MP3");

    // resolve_all uses enable_default_sources = true and appends LanguagePod101, LinguaLibre, Wiktionary in order
    let resolutions = client.resolve_all(&sources, &req);
    assert_eq!(resolutions.len(), 5);
    assert!(resolutions[0].error.is_none());
    assert!(resolutions[1].error.is_none());
    assert_eq!(resolutions[2].source, AudioSource::LanguagePod101);
    assert!(resolutions[2].error.is_some());
    assert_eq!(resolutions[3].source, AudioSource::LinguaLibre);
    assert!(resolutions[3].error.is_some());
    assert_eq!(resolutions[4].source, AudioSource::Wiktionary);
    assert!(resolutions[4].error.is_none());

    // If defaults are already present, they are not duplicated
    let with_defaults = vec![
        AudioSource::LinguaLibre,
        AudioSource::LanguagePod101,
        AudioSource::Wiktionary,
    ];
    let deduped = client.resolve_all(&with_defaults, &req);
    assert_eq!(deduped.len(), 3);

    let _ = handle.join().unwrap();

    // Serde round-trip checks
    let src_json = serde_json::to_string(&sources[0]).unwrap();
    let src_back: AudioSource = serde_json::from_str(&src_json).unwrap();
    assert_eq!(src_back, sources[0]);

    let resolved = ResolvedAudio {
        url: "http://example.com/a.mp3".to_string(),
        name: Some("Voice".to_string()),
        source: AudioSource::LanguagePod101,
        extra: Default::default(),
    };
    let res_back: ResolvedAudio =
        serde_json::from_str(&serde_json::to_string(&resolved).unwrap()).unwrap();
    assert_eq!(res_back, resolved);

    let dl_back: DownloadedAudio =
        serde_json::from_str(&serde_json::to_string(&downloaded).unwrap()).unwrap();
    assert_eq!(dl_back, downloaded);
}

#[test]
fn audio_client_sends_default_user_agent_header() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept connection");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req_text = String::from_utf8_lossy(&buf[..n]).to_string();

        let body = b"UA_OK";
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
        req_text
    });

    let client = AudioClient::new().unwrap();
    let req = AudioRequest::term_only("sehen", "de");
    let src = AudioSource::Custom {
        url: format!("{base_url}/ua.mp3"),
    };
    let audio = client
        .download_first_with_options(
            &[src],
            &req,
            &AudioQueryOptions {
                enable_default_sources: false,
                preferred_audio_index: None,
            },
        )
        .unwrap();
    assert_eq!(audio.data, b"UA_OK");

    let raw_http = handle.join().unwrap();
    let ua_line = raw_http
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("user-agent:"))
        .expect("expected User-Agent header on outgoing request");
    assert!(
        ua_line.contains("yomichanrs_audio/"),
        "unexpected User-Agent line: {ua_line}"
    );
}

#[test]
fn lingua_libre_and_wiktionary_resolve_and_download() {
    use yomichanrs_audio::wikimedia::{
        parse_wiktionary_filename, validate_lingua_libre_filename,
    };

    assert!(validate_lingua_libre_filename(
        "File:LL-Q188 (deu)-Lucas Werkmeister-sehen.wav",
        "deu",
        "Lucas Werkmeister",
        "sehen"
    ));
    assert!(!validate_lingua_libre_filename(
        "File:LL-Q188 (deu)-SomeoneElse-sehen.wav",
        "deu",
        "Lucas Werkmeister",
        "sehen"
    ));
    assert_eq!(
        parse_wiktionary_filename("File:De-at-sehen.ogg", "de", "sehen"),
        Some(Some("at"))
    );
    assert_eq!(
        parse_wiktionary_filename("File:De-Sehen2.ogg", "de", "sehen"),
        Some(None)
    );
    assert_eq!(
        parse_wiktionary_filename("File:De-sehen-other.ogg", "de", "sehen"),
        None
    );

    let (base, handle) = spawn_mock_server(
        move |path| {
            if path.contains("list=search") && path.contains("Lingua_Libre_pronunciation-deu") {
                MockResponse::ok(
                    "application/json",
                    r#"{"query":{"search":[
                        {"title":"File:LL-Q188 (deu)-Mathieu Kappler-sehen.wav"},
                        {"title":"File:LL-Q188 (deu)-Natschoba-sehen.wav"},
                        {"title":"File:Unrelated-file.wav"}
                    ]}}"#,
                )
            } else if path.contains("list=search") {
                MockResponse::ok(
                    "application/json",
                    r#"{"query":{"search":[
                        {"title":"File:De-Sehen.ogg"},
                        {"title":"File:De-at-sehen.ogg"}
                    ]}}"#,
                )
            } else if path.contains("prop=imageinfo") && path.contains("LL-Q188") {
                MockResponse::ok(
                    "application/json",
                    r#"{"query":{"pages":{
                        "1":{"title":"File:LL-Q188 (deu)-Mathieu Kappler-sehen.wav","imageinfo":[{"user":"Mathieu Kappler","url":"http://127.0.0.1/ll1.wav"}]},
                        "2":{"title":"File:LL-Q188 (deu)-Natschoba-sehen.wav","imageinfo":[{"user":"Natschoba","url":"http://127.0.0.1/ll2.wav"}]},
                        "3":{"title":"File:Unrelated-file.wav","imageinfo":[{"user":"Other","url":"http://127.0.0.1/bad.wav"}]}
                    }}}"#,
                )
            } else if path.contains("prop=imageinfo") {
                MockResponse::ok(
                    "application/json",
                    r#"{"query":{"pages":{
                        "10":{"title":"File:De-Sehen.ogg","imageinfo":[{"user":"Jeuwre","url":"http://127.0.0.1/w1.ogg"}]},
                        "11":{"title":"File:De-at-sehen.ogg","imageinfo":[{"user":"DerbethBot","url":"http://127.0.0.1/w2.ogg"}]}
                    }}}"#,
                )
            } else {
                MockResponse::ok("application/ogg", b"OGGS_DATA".to_vec())
            }
        },
        5,
    );

    let client = AudioClient::with_config(AudioClientConfig {
        wikimedia_api_url: format!("{base}/w/api.php"),
        ..Default::default()
    })
    .unwrap();
    let req = AudioRequest::term_only("sehen", "de");

    let ll = client.resolve_source(&AudioSource::LinguaLibre, &req).unwrap();
    assert_eq!(ll.len(), 2);
    assert_eq!(ll[0].name.as_deref(), Some("Mathieu Kappler"));
    assert_eq!(ll[1].name.as_deref(), Some("Natschoba"));

    let wik = client.resolve_source(&AudioSource::Wiktionary, &req).unwrap();
    assert_eq!(wik.len(), 2);
    assert_eq!(wik[0].name.as_deref(), Some("Jeuwre"));
    assert_eq!(wik[1].name.as_deref(), Some("(Austria) DerbethBot"));

    // Download the Ogg candidate from the local mock server
    let ogg_candidate = ResolvedAudio {
        url: format!("{base}/w2.ogg"),
        name: wik[1].name.clone(),
        source: AudioSource::Wiktionary,
        extra: Default::default(),
    };
    let downloaded = client.download(&ogg_candidate, &req).unwrap();
    assert_eq!(downloaded.extension, ".ogg");
    assert_eq!(downloaded.data, b"OGGS_DATA");
    assert_eq!(downloaded.suggested_filename(), "yomichan_audio_sehen.ogg");

    let _ = handle.join().unwrap();
}
