# [yomichan_rs](https://crates.io/crates/yomichan_rs) [![Crates.io](https://img.shields.io/crates/v/yomichan_rs.svg)](https://crates.io/crates/yomichan_rs)

A fast, thread-safe Rust dictionary lookup, deinflection, text scanning, term audio, and Anki integration engine modeled after [Yomitan](https://github.com/yomidevs/yomitan).

> [!NOTE]
> `yomichan_rs` is licensed under `GPL-3.0-or-later`. Standalone lower-level crates (`deinflector`, `yomichan_importer`, `anki_direct`) are `MIT`-licensed.

## Features

- **Streaming Dictionary Importing:** Parse Yomitan `.zip` archives or extracted dictionary folders (`index`, `tags`, `term`, `term_meta`, `kanji`, `kanji_meta`) directly into SQLite (`.ycd`) with progress callbacks.
- **Multi-Language Deinflection:** Japanese, Spanish, English, German, and Chinese/Cantonese via [`deinflector`](https://github.com/aramrw/deinflector).
- **Fast Lookup Modes:**
  - `Yomichan::search(text)` — full-sentence longest-match segmentation (`SearchResult { segments }`).
  - `Yomichan::search_first(text)` — offset-0 longest-match lookup for minimal latency.
  - `Yomichan::search_at_offset(text, byte_offset)` — hover lookup with UTF-8 boundary snapping and automatic word-start snapping for spaced scripts (`SearchResolution::Word`).
- **Rich Glossary & Frequency Data:** HTML + raw `styles.css` definitions, plain-text extraction, pitch accent, IPA, and normalized term frequencies (`get_frequencies` / `get_frequencies_bulk`).
- **Optional Term Audio (`audio` feature):** Resolve and download pronunciations from Lingua Libre, LanguagePod101, Wiktionary, Custom URL, and Custom JSON sources via `yomichanrs_audio`.
- **Optional Anki Integration (`anki` feature):** Build, update, deduplicate, and query Anki notes via AnkiConnect (`anki_direct`).

## Cargo Feature Flags

| Feature | Default | Description |
| :--- | :--- | :--- |
| `anki` | Off | Enables `yomichan_rs::anki` (`AnkiService` / `DisplayAnki`) and `anki_direct` integration. |
| `audio` | Off | Enables `yomichan_rs::audio`, `Yomichan::resolve_term_audio`, and `Yomichan::download_term_audio`. |
| `pprof` | Off | Enables optional flamegraph profiling in benchmarks/tests (Linux/macOS). |

With default features disabled (`default-features = false`), `yomichan_rs` has zero HTTP client or Anki dependencies.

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

## Optional Term Audio (`features = ["audio"]`)

```rust,no_run
use yomichan_rs::Yomichan;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ycd = Yomichan::new("path/to/db.ycd")?;
    let resolutions = ycd.resolve_term_audio("食べる", "たべる")?;
    println!("Resolved {} source(s)", resolutions.len());

    let downloaded = ycd.download_term_audio("食べる", "たべる", None)?;
    println!(
        "Downloaded {} bytes ({})",
        downloaded.data.len(),
        downloaded.suggested_filename()
    );
    Ok(())
}
```

## Optional Anki Integration (`features = ["anki"]`)

```rust,no_run
use yomichan_rs::Yomichan;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ycd = Yomichan::new("path/to/db.ycd")?;
    let anki = ycd.anki();

    anki.configure_note_creation_auto()?;
    let res = ycd.search("日本語")?;
    if let Some(entry) = res.segments.first().and_then(|s| s.entries.first()) {
        anki.add_entry(entry, Some("日本語を勉強しています。"))?;
    }
    Ok(())
}
```

## Benchmarks

Two self-contained benchmark harnesses are included (no external dictionary files required):

- **Criterion suite** ([`benches/translator_bench.rs`](benches/translator_bench.rs)): builds a synthetic 40,000-term `.ycd` database and measures `Merge`/`Group`/`Split`/`Simple` lookup modes, warm vs. cold `tag_cache`, hover vs. full-sentence segmentation, and 1-thread vs. 4-thread throughput.
- **Latency & allocation report** ([`examples/perf_report.rs`](examples/perf_report.rs)): prints `p50`/`p95`/`p99` latency, `ops/sec`, heap `allocs/op`, and `KB/op`.

```sh
# Criterion benchmark suite
cargo bench --bench translator_bench

# Latency percentiles + heap allocation profile on synthetic 40k-term DB
cargo run --release --example perf_report

# Run perf_report against your own .ycd database
YCD_BENCH_DB=/path/to/your.ycd YCD_BENCH_LANG=ja cargo run --release --example perf_report
```
