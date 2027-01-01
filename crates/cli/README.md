# yomichanrs_cli

CLI for [`yomichan_rs`](https://github.com/aramrw/yomichan_rs): dictionary management, text lookup, deinflection, and Anki note generation.

## Subcommands

- `dict` — Import and manage Yomitan dictionaries and profile language in a `.ycd` database.
- `lookup` — Scan and look up words in text.
- `anki` — Inspect Anki, configure mappings, query known terms, and build/push notes.
- `deinflect` — Deinflect words, match sentence tokens, or run the Anki highlighter NDJSON server.

Supports global `--db` (`YOMICHAN_DB`), `--json`, `--anki-port` (`ANKI_CONNECT_PORT`), and `-v`/`-vv` flags.

## Building

```sh
cargo install --path .
```

## License

GPL-3.0-or-later
