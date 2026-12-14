#[path = "../benches/common.rs"]
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{fence, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use yomichan_rs::database::DictionaryService;
use yomichan_rs::scanner::core::{SentenceParser, TextScanner};
use yomichan_rs::settings::core::ProfileOptions;
use yomichan_rs::translator::core::{FindTermsMode, Translator};
use yomichan_rs::Yomichan;

struct CountingAllocator;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static DEALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        System.dealloc(ptr, layout);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        if new_size > layout.size() {
            ALLOC_BYTES.fetch_add(new_size - layout.size(), Ordering::Relaxed);
        }
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn snapshot_allocs() -> (usize, usize, usize) {
    fence(Ordering::SeqCst);
    (
        ALLOC_COUNT.load(Ordering::Relaxed),
        ALLOC_BYTES.load(Ordering::Relaxed),
        DEALLOC_COUNT.load(Ordering::Relaxed),
    )
}

fn percentile_us(sorted_ns: &[u128], p: f64) -> f64 {
    if sorted_ns.is_empty() {
        return 0.0;
    }
    let idx = ((sorted_ns.len() - 1) as f64 * p).round() as usize;
    sorted_ns[idx] as f64 / 1_000.0
}

fn measure_case<F: FnMut()>(name: &str, warmup: usize, iters: usize, mut f: F) {
    for _ in 0..warmup {
        f();
    }

    let mut samples_ns = Vec::with_capacity(iters);
    let (start_allocs, start_bytes, _) = snapshot_allocs();
    let total_start = Instant::now();

    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        samples_ns.push(t0.elapsed().as_nanos());
    }

    let total_elapsed = total_start.elapsed();
    let (end_allocs, end_bytes, _) = snapshot_allocs();

    samples_ns.sort_unstable();
    let p50 = percentile_us(&samples_ns, 0.50);
    let p95 = percentile_us(&samples_ns, 0.95);
    let p99 = percentile_us(&samples_ns, 0.99);
    let ops_sec = iters as f64 / total_elapsed.as_secs_f64();
    let allocs_per_op = (end_allocs - start_allocs) as f64 / iters as f64;
    let kb_per_op = ((end_bytes - start_bytes) as f64 / iters as f64) / 1024.0;

    println!(
        "{name:<38} | {p50:>8.1} | {p95:>8.1} | {p99:>8.1} | {ops_sec:>9.1} | {allocs_per_op:>9.1} | {kb_per_op:>8.2}"
    );
}

fn print_header() {
    println!(
        "{:<38} | {:>8} | {:>8} | {:>8} | {:>9} | {:>9} | {:>8}",
        "Benchmark Case", "p50 (us)", "p95 (us)", "p99 (us)", "ops/sec", "allocs/op", "KB/op"
    );
    println!("{}", "-".repeat(105));
}

fn run_real_db_suite(db_path: &str) {
    println!("Running perf_report against user DB: {db_path}");
    let ycd = Yomichan::new(db_path).expect("failed to open YCD_BENCH_DB");
    if let Ok(lang) = std::env::var("YCD_BENCH_LANG") {
        let _ = ycd.set_language(&lang);
    }

    let probe = std::env::var("YCD_BENCH_QUERY").unwrap_or_else(|_| "食べさせられたくなかった".to_string());
    let sentence = std::env::var("YCD_BENCH_SENTENCE")
        .unwrap_or_else(|_| common::BENCH_SENTENCE.to_string());

    print_header();
    measure_case("yomichan::search_first(query)", 20, 400, || {
        let _ = std::hint::black_box(ycd.search_first(&probe));
    });
    measure_case("yomichan::search_structured(sentence)", 10, 120, || {
        let _ = std::hint::black_box(ycd.search_structured(&sentence));
    });
}

fn run_synthetic_suite() {
    println!("Building synthetic 40,000-term .ycd database...");
    let build_t0 = Instant::now();
    let synth = common::build_synthetic_db("yomichan_perf_report", 40_000);
    println!("Synthetic DB ready in {:.2?}\n", build_t0.elapsed());

    let db_service: Arc<dyn DictionaryService> = synth.db.clone();
    let translator = Translator::new(db_service.clone());
    let scanner = Arc::new(TextScanner::new(db_service));
    let opts: &ProfileOptions = &synth.profile_options;

    print_header();

    for (label, mode) in [
        ("translator::find_terms[Merge](verb)", FindTermsMode::Merge),
        ("translator::find_terms[Group](verb)", FindTermsMode::Group),
        ("translator::find_terms[Split](verb)", FindTermsMode::Split),
        ("translator::find_terms[Simple](verb)", FindTermsMode::Simple),
    ] {
        let find_opts = common::make_find_terms_options(mode, opts);
        measure_case(label, 30, 400, || {
            let res = translator.find_terms(mode, "食べさせられたくなかった", &find_opts);
            assert!(!res.dictionary_entries.is_empty());
            std::hint::black_box(res);
        });
    }

    let merge_opts = common::make_find_terms_options(FindTermsMode::Merge, opts);
    measure_case("translator::warm_tags(homograph)", 30, 400, || {
        let res = translator.find_terms(FindTermsMode::Merge, "かける", &merge_opts);
        assert!(res.dictionary_entries.len() >= 4);
        std::hint::black_box(res);
    });
    measure_case("translator::cold_tags(homograph)", 10, 200, || {
        translator.tag_cache.write().clear();
        let res = translator.find_terms(FindTermsMode::Merge, "かける", &merge_opts);
        assert!(res.dictionary_entries.len() >= 4);
        std::hint::black_box(res);
    });

    measure_case("scanner::search_at_start(verb)", 30, 400, || {
        let res = scanner.search_at_start("食べさせられたくなかった", opts);
        std::hint::black_box(res.and_then(SentenceParser::parse_first_segment));
    });
    measure_case("scanner::search_at_start(homograph)", 30, 400, || {
        let res = scanner.search_at_start("かける", opts);
        std::hint::black_box(res.and_then(SentenceParser::parse_first_segment));
    });
    measure_case("scanner::search_at_start(ascii_miss)", 50, 800, || {
        let res = scanner.search_at_start("zzzzzzzzzz", opts);
        std::hint::black_box(res);
    });
    measure_case("scanner::search_sentence(35_chars)", 15, 120, || {
        let res = scanner.search_sentence(common::BENCH_SENTENCE, opts);
        std::hint::black_box(res.map(SentenceParser::parse_to_structured));
    });

    // Multi-threaded SQLite Mutex + RwLock contention check
    let queries = [
        "食べさせられたくなかった",
        "飲まなければならなかった",
        "歩いている",
        "かける",
        "とる",
        "友達",
        "美味しい",
        "ラーメン",
    ];
    let total_lookups = 400usize;
    let batch: Vec<&str> = queries.into_iter().cycle().take(total_lookups).collect();

    let t1_start = Instant::now();
    for &q in &batch {
        std::hint::black_box(scanner.search_at_start(q, opts));
    }
    let t1_elapsed = t1_start.elapsed();

    let t4_start = Instant::now();
    std::thread::scope(|s| {
        for chunk in batch.chunks(total_lookups / 4) {
            let scanner_ref = &scanner;
            s.spawn(move || {
                for &q in chunk {
                    std::hint::black_box(scanner_ref.search_at_start(q, opts));
                }
            });
        }
    });
    let t4_elapsed = t4_start.elapsed();

    let t1_qps = total_lookups as f64 / t1_elapsed.as_secs_f64();
    let t4_qps = total_lookups as f64 / t4_elapsed.as_secs_f64();
    println!(
        "\nConcurrency scaling (400 hover lookups): 1T = {:.2?} ({:.1} ops/s) | 4T = {:.2?} ({:.1} ops/s) | speedup = {:.2}x",
        t1_elapsed,
        t1_qps,
        t4_elapsed,
        t4_qps,
        t4_qps / t1_qps
    );
}

fn main() {
    if let Ok(db_path) = std::env::var("YCD_BENCH_DB") {
        run_real_db_suite(&db_path);
    } else {
        run_synthetic_suite();
    }
}
