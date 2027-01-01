# `yomichan_rs`

A fast, modular Rust workspace for Yomitan-compatible dictionary lookup, deinflection, archive importing, term audio, text scanning, and Anki integration — **100% stable Rust**.

Created and maintained by [@aramrw](https://github.com/aramrw).

## Workspace Crates

Use `yomichan_rs` for the full engine, or pull in only the standalone crate you need (Cargo only compiles what you depend on, even from git):

| Crate | Path | Role | License |
| :--- | :--- | :--- | :--- |
| **`deinflector`** | [`crates/deinflector/`](crates/deinflector/) | Multi-language deinflection & text preprocessors (`ja`, `es`, `en`, `de`, `zh`) | `MIT` |
| **`yomichanrs-importer`** | [`crates/importer/`](crates/importer/) | Fast Yomitan `.zip` / folder archive parser & streaming batch importer | `MIT` |
| **`yomichanrs-models`** | [`crates/models/`](crates/models/) | Pure `serde` output models & UTF-8 hover-slice helpers (zero SQLite, zero HTTP) | `MIT` |
| **`yomichanrs-audio`** | [`crates/audio/`](crates/audio/) | Synchronous term audio resolver/downloader (`rustls-tls`) | `GPL-3.0-or-later` |
| **`yomichan_rs`** | [`crates/yomichan_rs/`](crates/yomichan_rs/) | Core SQLite (`.ycd`) dictionary engine, scanner, translator, settings & optional `anki`/`audio` | `GPL-3.0-or-later` |
| **`yomichanrs-cli`** | [`crates/cli/`](crates/cli/) | CLI for dictionary management, lookups, and Anki note generation | `GPL-3.0-or-later` |

## Installing the CLI

```sh
cargo install --git https://github.com/aramrw/yomichan_rs yomichanrs-cli
```

## Using as a Library

Add the full engine (stable Rust):

```toml
[dependencies]
yomichan_rs = { git = "https://github.com/aramrw/yomichan_rs" }
# Optional batteries: features = ["anki", "audio"]
```

Or depend on just a single companion crate:

```toml
[dependencies]
deinflector = { git = "https://github.com/aramrw/yomichan_rs" }
yomichanrs-importer = { git = "https://github.com/aramrw/yomichan_rs", features = ["full"] }
yomichanrs-models = { git = "https://github.com/aramrw/yomichan_rs" }
yomichanrs-audio = { git = "https://github.com/aramrw/yomichan_rs" }
```

### Cargo Feature Flags (`yomichan_rs`)

| Feature | Default | Description |
| :--- | :--- | :--- |
| `anki` | Off | Enables `yomichan_rs::anki` (`AnkiService` / `DisplayAnki`) via [`anki_direct`](https://github.com/aramrw/anki_direct). |
| `audio` | Off | Enables `yomichan_rs::audio`, `Yomichan::resolve_term_audio`, and `Yomichan::download_term_audio`. |
| `pprof` | Off | Enables optional flamegraph profiling in benchmarks/tests (Linux/macOS). |

## Quick Start

```rust,no_run
use yomichan_rs::Yomichan;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Open or create a .ycd SQLite database
    let ycd = Yomichan::new("path/to/db.ycd")?;

    // 2. Import Yomitan dictionary archives (.zip or extracted folders)
    ycd.import_dictionaries(&["path/to/jmdict.zip"])?;

    // 3. Configure active language & persist settings
    ycd.set_language("ja")?;
    ycd.save_settings()?;

    // 4. Search a sentence (segmented into matched terms + unmatched text)
    let result = ycd.search("日本語が好きです")?;
    for segment in &result.segments {
        for entry in &segment.entries {
            for linked in entry.linked_definitions() {
                println!("Meaning from {}:", linked.definition.dictionary);
                for hw in linked.headwords {
                    println!("  {} ({})", hw.term, hw.reading);
                }
            }
        }
    }

    // 5. Low-latency hover lookup at a UTF-8 byte offset
    if let Some(hit) = ycd.search_at_offset("日本語が好きです", 0)? {
        if let Some(seg) = hit.segment {
            println!("Hovered: {}", seg.text);
        }
    }

    Ok(())
}
```

## Development & Testing

```sh
cargo +stable check --workspace --all-targets --all-features
cargo +stable check -p yomichan_rs --no-default-features
cargo +stable nextest run --workspace --all-features --status-level fail --final-status-level slow
cargo +stable test --doc --workspace --all-features
```
