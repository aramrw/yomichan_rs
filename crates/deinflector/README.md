# [deinflector](https://crates.io/crates/deinflector) [![Crates.io](https://img.shields.io/crates/v/deinflector.svg)](https://crates.io/crates/deinflector)

### Multi Language Transformer (for [yomichan_rs](https://github.com/aramrw/yomichan_rs))
- This library is the language agnostic internal deinflector for [yomichan_rs](https://github.com/aramrw/yomichan_rs). 
- It attempts to be a 1 to 1 reimplementation of [Yomitan's](https://github.com/yomidevs/yomitan?tab=readme-ov-file#yomitan) [MultiLanguageTransformer](https://github.com/yomidevs/yomitan/blob/2fc09f9b2d2f130ea18ae117be15f5683bc13440/ext/js/language/multi-language-transformer.js#L21). 

### Roadmap (Soft Priority Ordering)
- [x] Japanese
- [x] English
- [x] Spanish
- [x] German
- [ ] Arabic
- [ ] Farsi
- [ ] Russian
- [ ] Korean
- [ ] Italian

### Usage Example (Library)

```rust
use deinflector::multi_language_transformer::MultiLanguageTransformer;

fn main() {
    let mlt = MultiLanguageTransformer::default();

    for candidate in mlt.transform("de", "aufgemacht") {
        let reasons: Vec<&str> = candidate.trace.iter().map(|f| f.transform.as_str()).collect();
        println!("{} ({:?})", candidate.text, reasons);
    }

    // Also works with "ja", "en", "es", etc.
    for candidate in mlt.transform("es", "atorada") {
        println!("{}", candidate.text);
    }
}
```

### Usage Example (CLI)

```sh
# Deinflect a word
cargo run --bin deinflector -- -l de aufgemacht
cargo run --bin deinflector -- -l es --json atorada

# Match tokens in a sentence against a dictionary form
cargo run --bin deinflector -- match -l es --target atorar --json comida atorada

# Persistent JSON-lines server mode (stdin -> stdout)
cargo run --bin deinflector -- serve
```

### Benchmarks

The Criterion benchmark suite in [`benches/deinflector_bench.rs`](benches/deinflector_bench.rs) covers per-language single-token deinflection, 64-token corpus throughput, Japanese 40-char hover sliding windows, pathological misses, text processors, and cold-start lazy initialization.

```sh
# Full Criterion run (generates HTML reports in target/criterion/)
cargo bench --bench deinflector_bench

# Faster iteration run
cargo bench --bench deinflector_bench -- --warm-up-time 1 --measurement-time 2

# Filter to a specific benchmark group
cargo bench --bench deinflector_bench -- single_token
```

### Adding a new language
- Should read this first before adding a language [Adding Language Yomitan Docs](https://github.com/yomidevs/yomitan/blob/master/docs/development/language-features.md)
#### Rough Outline
- Fork this repo's main branch, then make a branch for your PR. 
- Find new [language/`<iso>` folder](https://github.com/yomidevs/yomitan/tree/2fc09f9b2d2f130ea18ae117be15f5683bc13440/ext/js/language) from Yomitan
- Translate `<iso>`.transforms (and helper) files to rust
   - Convert Yomitan's `LanguageTransformer` js tests to rust tests at the bottom of the new files.

#### Performance Guidelines (Important)
Because the BFS loop tests active rules on every intermediate candidate during a lookup (and across every character offset on hover), rule representation has a large effect on latency:
- **Avoid `RuleMatcher::Regex` (`fancy_regex`) whenever possible:** Prefer `inflection(..., RuleType::Suffix | RuleType::Prefix | RuleType::WholeWord)`, `generic_stem_change_rule`, `special_cased_stem_change_rule`, or a dedicated native `RuleMatcher` variant using slice checks.
- **Keep literal endings non-empty so transforms bucket in O(1):** `TransformIndex::SuffixLastChar` and `LanguageTransformer::suffix_transforms_by_last_char` dispatch transforms in O(1) by trailing character whenever every rule in a transform has bounded, non-empty endings. Even one unconstrained/empty-ending rule inside a transform moves that transform into `other_transforms` (checked on every candidate), though `TransformIndex::Mixed` still indexes the remaining rules inside it.
- **Guard unconstrained rules cheaply:** If a language genuinely needs an endingless stem rule (like German umlaut restoration) or a custom matcher, add fast byte/ASCII/whitespace early-rejects (`!text.is_ascii()`, `text.contains(' ')`, etc.) and keep the unconstrained rule count minimal.
- **Measure after adding a language:** Run `cargo bench --bench deinflector_bench` (checking both single-token chains and pathological miss latency) and verify regex-free languages assert zero `RuleMatcher::Regex` instances in unit tests.
