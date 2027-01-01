use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use deinflector::language_d::TextProcessorSetting;
use deinflector::multi_language_transformer::MultiLanguageTransformer;
use deinflector::text_processors::{
    normalize_radicals, DECAPITALIZE, REMOVE_ALPHABETIC_DIACRITICS,
};

fn warmed_transformer() -> MultiLanguageTransformer {
    let mlt = MultiLanguageTransformer::default();
    // Pre-initialize all target languages so steady-state benchmarks do not include OnceLock init.
    let _ = mlt.transform("ja", "食べた");
    let _ = mlt.transform("es", "comiendo");
    let _ = mlt.transform("de", "gemacht");
    let _ = mlt.transform("en", "running");
    mlt
}

fn bench_single_token(c: &mut Criterion) {
    let mlt = warmed_transformer();
    let mut group = c.benchmark_group("deinflector_single_token");

    let cases = [
        ("ja_食べさせられたくなかった", "ja", "食べさせられたくなかった"),
        ("ja_飲まなければならなかった", "ja", "飲まなければならなかった"),
        ("ja_歩いている", "ja", "歩いている"),
        ("ja_面白くなかった", "ja", "面白くなかった"),
        ("ja_静かじゃなかった", "ja", "静かじゃなかった"),
        ("es_dándomelo", "es", "dándomelo"),
        ("es_habíamos", "es", "habíamos"),
        ("es_estuvieron", "es", "estuvieron"),
        ("es_comiéndoselo", "es", "comiéndoselo"),
        ("de_anzugreifen", "de", "anzugreifen"),
        ("de_aufgemacht", "de", "aufgemacht"),
        ("de_größeren", "de", "größeren"),
        ("de_gegangen", "de", "gegangen"),
        ("en_unbelievable", "en", "unbelievable"),
        ("en_running", "en", "running"),
        ("en_happiest", "en", "happiest"),
        ("en_boxes", "en", "boxes"),
    ];

    for (name, lang, token) in cases {
        group.bench_with_input(BenchmarkId::from_parameter(name), &token, |b, &tok| {
            b.iter(|| black_box(mlt.transform(black_box(lang), black_box(tok))));
        });
    }

    group.finish();
}

fn bench_corpus_throughput(c: &mut Criterion) {
    let mlt = warmed_transformer();
    let mut group = c.benchmark_group("deinflector_corpus_throughput");

    let ja_base = [
        "食べさせられたくなかった",
        "飲まなければならなかった",
        "歩いている",
        "面白くなかった",
        "静かじゃなかった",
        "書いてしまった",
        "読まされる",
        "見られなかった",
        "作られていました",
        "考えさせたい",
        "話したくない",
        "行かなかった",
        "使われている",
        "美しくなかった",
        "勉強しています",
        "持ってきてください",
    ];
    let ja_corpus: Vec<&str> = ja_base.into_iter().cycle().take(64).collect();

    group.throughput(Throughput::Elements(ja_corpus.len() as u64));
    group.bench_function("ja_64_tokens", |b| {
        b.iter(|| {
            let mut total = 0usize;
            for &tok in &ja_corpus {
                total += mlt.transform("ja", black_box(tok)).len();
            }
            black_box(total)
        });
    });

    let latin_base: [(&str, &str); 16] = [
        ("es", "dándomelo"),
        ("es", "habíamos"),
        ("es", "estuvieron"),
        ("es", "comiéndoselo"),
        ("es", "cantábamos"),
        ("es", "diciéndonoslo"),
        ("de", "anzugreifen"),
        ("de", "aufgemacht"),
        ("de", "größeren"),
        ("de", "gegangen"),
        ("de", "zurückgekommen"),
        ("en", "unbelievable"),
        ("en", "running"),
        ("en", "happiest"),
        ("en", "boxes"),
        ("en", "stopped"),
    ];
    let latin_corpus: Vec<(&str, &str)> = latin_base.into_iter().cycle().take(64).collect();

    group.throughput(Throughput::Elements(latin_corpus.len() as u64));
    group.bench_function("es_de_en_64_tokens", |b| {
        b.iter(|| {
            let mut total = 0usize;
            for &(lang, tok) in &latin_corpus {
                total += mlt.transform(lang, black_box(tok)).len();
            }
            black_box(total)
        });
    });

    group.finish();
}

fn bench_hover_sliding_window(c: &mut Criterion) {
    let mlt = warmed_transformer();
    let sentence =
        "昨日友達と一緒に美味しいラーメンを食べさせられたくなかったのに結局全部食べてしまった";
    let char_offsets: Vec<usize> = sentence.char_indices().map(|(i, _)| i).collect();

    // Count exact total window evaluations across all character offsets (up to 20 chars each)
    let mut windows = 0u64;
    for start in 0..char_offsets.len() {
        let max_len = (char_offsets.len() - start).min(20);
        windows += max_len as u64;
    }

    let mut group = c.benchmark_group("deinflector_hover_sliding_window");
    group.throughput(Throughput::Elements(windows));
    group.bench_function("ja_40char_sentence_all_offsets", |b| {
        b.iter(|| {
            let mut total = 0usize;
            for start in 0..char_offsets.len() {
                let start_byte = char_offsets[start];
                let max_end = (start + 20).min(char_offsets.len());
                for end in (start + 1)..=max_end {
                    let end_byte = if end == char_offsets.len() {
                        sentence.len()
                    } else {
                        char_offsets[end]
                    };
                    let slice = &sentence[start_byte..end_byte];
                    total += mlt.transform("ja", black_box(slice)).len();
                }
            }
            black_box(total)
        });
    });
    group.finish();
}

fn bench_pathological_rejection(c: &mut Criterion) {
    let mlt = warmed_transformer();
    let mut group = c.benchmark_group("deinflector_pathological_rejection");

    let ascii_64 = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789xy";
    let unmatched_cjk_40 = "亜唖娃阿哀愛挨姶逢葵茜穐悪握渥旭葦芦鯵梓圧斡扱宛姐虻飴絢綾鮎或粟袷";
    let repeated_diacritics_64 = "áéíóúñÁÉÍÓÚÑüÜàèìòùâêîôûäëïöüáéíóúñÁÉÍÓÚÑüÜàèìòùâêîôûäëïöüáéíóúñ";

    group.bench_function("ja_64_ascii_miss", |b| {
        b.iter(|| black_box(mlt.transform("ja", black_box(ascii_64))));
    });
    group.bench_function("ja_40_unmatched_kanji", |b| {
        b.iter(|| black_box(mlt.transform("ja", black_box(unmatched_cjk_40))));
    });
    group.bench_function("es_64_accented_miss", |b| {
        b.iter(|| black_box(mlt.transform("es", black_box(repeated_diacritics_64))));
    });

    group.finish();
}

fn bench_text_processors(c: &mut Criterion) {
    let mut group = c.benchmark_group("deinflector_text_processors");
    let accented = "El Niño jugó fútbol rápidamente en Múnich con ü, ä, ö y ß";
    let plain_ascii = "The quick brown fox jumps over the lazy dog without accents";
    let mixed_radicals = "⼀⾔⾕⾖⾷⾺⾻⾿⿓⼀⾔⾕日本漢字";

    group.bench_function("remove_diacritics_accented", |b| {
        b.iter(|| {
            black_box((REMOVE_ALPHABETIC_DIACRITICS.process)(
                black_box(accented),
                TextProcessorSetting::Bool(true),
            ))
        });
    });
    group.bench_function("remove_diacritics_ascii", |b| {
        b.iter(|| {
            black_box((REMOVE_ALPHABETIC_DIACRITICS.process)(
                black_box(plain_ascii),
                TextProcessorSetting::Bool(true),
            ))
        });
    });
    group.bench_function("normalize_radicals_mixed", |b| {
        b.iter(|| black_box(normalize_radicals(black_box(mixed_radicals))));
    });
    group.bench_function("decapitalize_ascii", |b| {
        b.iter(|| {
            black_box((DECAPITALIZE.process)(
                black_box(accented),
                TextProcessorSetting::Bool(true),
            ))
        });
    });

    group.finish();
}

fn bench_cold_start_lazy_init(c: &mut Criterion) {
    let mut group = c.benchmark_group("deinflector_cold_start");
    group.sample_size(40);
    group.bench_function("lazy_init_ja_only_and_first_transform", |b| {
        b.iter(|| {
            let mlt = MultiLanguageTransformer::default();
            black_box(mlt.transform("ja", black_box("食べました")))
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_single_token,
    bench_corpus_throughput,
    bench_hover_sliding_window,
    bench_pathological_rejection,
    bench_text_processors,
    bench_cold_start_lazy_init
);
criterion_main!(benches);
