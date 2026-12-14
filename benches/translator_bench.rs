mod common;

use std::sync::Arc;
use std::time::Duration;

use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use yomichan_rs::database::DictionaryService;
use yomichan_rs::scanner::core::{SentenceParser, TextScanner};
use yomichan_rs::translator::core::{FindTermsMode, Translator};

fn all_translator_benches(c: &mut Criterion) {
    let synth = common::build_synthetic_db("yomichan_bench", 40_000);
    let db_service: Arc<dyn DictionaryService> = synth.db.clone();
    let translator = Translator::new(db_service.clone());
    let scanner = Arc::new(TextScanner::new(db_service));

    // Smoke-verify synthetic DB decode before timing
    let warm_verb = translator.find_terms(
        FindTermsMode::Merge,
        "食べさせられたくなかった",
        &common::make_find_terms_options(FindTermsMode::Merge, &synth.profile_options),
    );
    assert!(
        !warm_verb.dictionary_entries.is_empty(),
        "synthetic DB must resolve inflected verb"
    );

    let warm_homo = translator.find_terms(
        FindTermsMode::Merge,
        "かける",
        &common::make_find_terms_options(FindTermsMode::Merge, &synth.profile_options),
    );
    assert!(
        warm_homo.dictionary_entries.len() >= 4,
        "synthetic DB must resolve homographs"
    );

    // 1. Translator::find_terms across all output modes
    {
        let mut group = c.benchmark_group("translator_find_terms_modes");
        for (mode_name, mode) in [
            ("merge", FindTermsMode::Merge),
            ("group", FindTermsMode::Group),
            ("split", FindTermsMode::Split),
            ("simple", FindTermsMode::Simple),
        ] {
            let find_opts = common::make_find_terms_options(mode, &synth.profile_options);
            group.bench_with_input(
                BenchmarkId::new(mode_name, "食べさせられたくなかった"),
                &find_opts,
                |b, opts| {
                    b.iter(|| {
                        black_box(translator.find_terms(
                            mode,
                            black_box("食べさせられたくなかった"),
                            opts,
                        ))
                    });
                },
            );
            group.bench_with_input(
                BenchmarkId::new(mode_name, "かける"),
                &find_opts,
                |b, opts| {
                    b.iter(|| black_box(translator.find_terms(mode, black_box("かける"), opts)));
                },
            );
        }
        group.finish();
    }

    // 2. Warm vs cold tag_cache on homograph merge
    {
        let mut group = c.benchmark_group("translator_tag_cache");
        let find_opts =
            common::make_find_terms_options(FindTermsMode::Merge, &synth.profile_options);
        // Warm tag cache once
        let _ = translator.find_terms(FindTermsMode::Merge, "かける", &find_opts);

        group.bench_function("warm_tag_cache_homograph", |b| {
            b.iter(|| {
                black_box(translator.find_terms(
                    FindTermsMode::Merge,
                    black_box("かける"),
                    &find_opts,
                ))
            });
        });

        group.bench_function("cold_tag_cache_homograph", |b| {
            b.iter(|| {
                translator.tag_cache.write().clear();
                black_box(translator.find_terms(
                    FindTermsMode::Merge,
                    black_box("かける"),
                    &find_opts,
                ))
            });
        });
        group.finish();
    }

    // 3. TextScanner hover (search_at_start) vs full-sentence structured parse
    {
        let mut group = c.benchmark_group("scanner_hover_vs_structured");
        for (name, input) in [
            ("hover_inflected_verb", "食べさせられたくなかった"),
            ("hover_homograph", "かける"),
            ("hover_miss_ascii", "zzzzzzzzzz"),
        ] {
            group.bench_function(name, |b| {
                b.iter(|| {
                    let res = scanner.search_at_start(black_box(input), &synth.profile_options);
                    black_box(res.and_then(SentenceParser::parse_first_segment))
                });
            });
        }

        group.bench_function("full_sentence_structured_35_chars", |b| {
            b.iter(|| {
                let res = scanner
                    .search_sentence(black_box(common::BENCH_SENTENCE), &synth.profile_options);
                black_box(res.map(SentenceParser::parse_to_structured))
            });
        });
        group.finish();
    }

    // 4. 200-lookup batch throughput: 1 thread vs 4 threads sharing Arc<TextScanner>
    {
        let queries: [&str; 10] = [
            "食べさせられたくなかった",
            "飲まなければならなかった",
            "歩いている",
            "面白くなかった",
            "かける",
            "とる",
            "友達",
            "美味しい",
            "ラーメン",
            "考える",
        ];
        let batch: Vec<&str> = queries.into_iter().cycle().take(200).collect();

        let mut group = c.benchmark_group("scanner_batch_concurrency");
        group.throughput(Throughput::Elements(batch.len() as u64));

        group.bench_function("single_thread_200_lookups", |b| {
            b.iter(|| {
                let mut hits = 0usize;
                for &q in &batch {
                    if let Some(res) = scanner.search_at_start(black_box(q), &synth.profile_options)
                    {
                        if SentenceParser::parse_first_segment(res).is_some() {
                            hits += 1;
                        }
                    }
                }
                black_box(hits)
            });
        });

        group.bench_function("four_threads_200_lookups", |b| {
            b.iter(|| {
                std::thread::scope(|s| {
                    let mut handles = Vec::with_capacity(4);
                    for chunk in batch.chunks(50) {
                        let scanner_ref = &scanner;
                        let opts_ref = &synth.profile_options;
                        handles.push(s.spawn(move || {
                            let mut hits = 0usize;
                            for &q in chunk {
                                if let Some(res) = scanner_ref.search_at_start(black_box(q), opts_ref)
                                {
                                    if SentenceParser::parse_first_segment(res).is_some() {
                                        hits += 1;
                                    }
                                }
                            }
                            hits
                        }));
                    }
                    let mut total = 0usize;
                    for h in handles {
                        total += h.join().unwrap();
                    }
                    black_box(total)
                })
            });
        });
        group.finish();
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(50)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(2));
    targets = all_translator_benches
}
criterion_main!(benches);
