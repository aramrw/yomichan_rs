# `yomichanrs-importer`

A fast pure-Rust Yomichan/Yomitan dictionary archive deserializer (`.zip` or extracted folder), part of the [`yomichan_rs`](https://github.com/aramrw/yomichan_rs) workspace.

## Features

- **Full collection or streaming import**: `import_dictionary` loads everything into `DatabaseDictionaryData`; `import_dictionary_streaming` emits `ImportBatch` chunks as bank files finish parsing.
- **Zero-AST HTML rendering**: renders Yomitan structured content directly to HTML strings during deserialization, with `strip_html_to_plain_text` for single-pass plain-text extraction.
- **Optional acceleration**: `rayon` (parallel bank parsing), `simd` (`simd-json`), or `full` (`rayon` + `simd`).

## Usage

```toml
[dependencies]
yomichanrs-importer = { git = "https://github.com/aramrw/yomichan_rs", features = ["full"] }
```

### Load entire dictionary

```rust
use yomichanrs_importer::import_dictionary;

let data = import_dictionary("path/to/dictionary.zip")?;
println!("{} ({} terms)", data.summary.title, data.term_list.len());
```

### Stream batches (low memory)

```rust
use yomichanrs_importer::{ImportBatch, import_dictionary_streaming};

let summary = import_dictionary_streaming("path/to/dictionary.zip", |batch| {
    match batch {
        ImportBatch::Terms(terms) => { /* write terms */ }
        ImportBatch::TermMeta(meta) => { /* write frequency/pitch/IPA */ }
        ImportBatch::Kanji(kanji) => { /* write kanji entries */ }
        ImportBatch::KanjiMeta(meta) => { /* write kanji meta */ }
        ImportBatch::Tags(tags) => { /* write tag definitions */ }
    }
    Ok(())
})?;
```

### Plain text from HTML definitions

```rust
use yomichanrs_importer::structured_content::strip_html_to_plain_text;

let text = strip_html_to_plain_text("<div><ul><li>to eat</li></ul></div>");
```

## How `yomichan_rs` uses it

[`yomichan_rs`](https://github.com/aramrw/yomichan_rs) runs `import_dictionary_streaming` on a producer thread, serializing each `ImportBatch` and sending it over a bounded `sync_channel` to a SQLite writer thread so large dictionaries import with minimal memory overhead.

## Cargo features

| Feature | Description |
|---|---|
| `rayon` | Parallelize bank parsing across CPU cores |
| `simd` | Use `simd-json` for JSON parsing |
| `full` | Enables `rayon` and `simd` |
| `trace` | Enables `tracing` debug logs |

## License

MIT
