use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use yomichan_rs::database::dictionary_database::DictionaryDatabase;
use yomichan_rs::database::dictionary_importer::import_dictionary;
use yomichan_rs::settings::core::YomichanOptions;
use zip::ZipArchive;

struct ZipStats {
    zip_mb: f64,
    uncompressed_mb: f64,
    file_count: usize,
    term_banks: usize,
    meta_banks: usize,
    kanji_banks: usize,
}

fn inspect_zip(path: &Path) -> ZipStats {
    let zip_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let file = fs::File::open(path).expect("open zip for stats");
    let mut archive = ZipArchive::new(file).expect("parse zip");
    let mut uncompressed = 0u64;
    let mut term_banks = 0usize;
    let mut meta_banks = 0usize;
    let mut kanji_banks = 0usize;
    let total = archive.len();
    for i in 0..total {
        if let Ok(entry) = archive.by_index(i) {
            uncompressed += entry.size();
            let name = entry.name();
            if name.contains("term_bank") {
                term_banks += 1;
            } else if name.contains("term_meta_bank") || name.contains("kanji_meta_bank") {
                meta_banks += 1;
            } else if name.contains("kanji_bank") {
                kanji_banks += 1;
            }
        }
    }
    ZipStats {
        zip_mb: zip_bytes as f64 / (1024.0 * 1024.0),
        uncompressed_mb: uncompressed as f64 / (1024.0 * 1024.0),
        file_count: total,
        term_banks,
        meta_banks,
        kanji_banks,
    }
}

fn dir_or_file_size_mb(ycd_path: &Path) -> f64 {
    let main_sz = fs::metadata(ycd_path).map(|m| m.len()).unwrap_or(0);
    let wal_sz = fs::metadata(format!("{}-wal", ycd_path.display()))
        .map(|m| m.len())
        .unwrap_or(0);
    (main_sz + wal_sz) as f64 / (1024.0 * 1024.0)
}

fn remove_ycd(ycd_path: &Path) {
    let _ = fs::remove_file(ycd_path);
    let _ = fs::remove_file(format!("{}-wal", ycd_path.display()));
    let _ = fs::remove_file(format!("{}-shm", ycd_path.display()));
}

fn bench_single_zip(zip_path: &Path) {
    let name = zip_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dict.zip");
    let stats = inspect_zip(zip_path);
    println!(
        "\n=== {} ({:.2} MB zip -> {:.2} MB raw JSON, {} files: {} term / {} meta / {} kanji banks) ===",
        name, stats.zip_mb, stats.uncompressed_mb, stats.file_count, stats.term_banks, stats.meta_banks, stats.kanji_banks
    );

    // Stage 1: pure yomichanrs_importer::import_dictionary (unzip to temp -> JSON parse -> HTML -> DatabaseDictionaryData)
    let s1_start = Instant::now();
    let parsed = match yomichanrs_importer::import_dictionary(zip_path) {
        Ok(p) => p,
        Err(e) => {
            println!("  Stage 1 ERROR: {e}");
            return;
        }
    };
    let s1_dur: Duration = s1_start.elapsed();

    // Measure how much of Stage 2 is term mapping + postcard serialization (`native_model::encode`)
    let encode_start = Instant::now();
    let mut encoded_bytes = 0usize;
    let sample_len = parsed.term_list.len().min(50_000);
    for t in parsed.term_list.iter().take(sample_len) {
        let entry = yomichan_rs::database::dictionary_database::DatabaseTermEntry {
            id: t.0.clone(),
            expression: t.1.clone(),
            reading: t.2.clone(),
            expression_reverse: t.3.clone(),
            reading_reverse: t.4.clone(),
            definition_tags: t.5.as_ref().map(|s| s.to_string()),
            tags: t.6.as_ref().map(|s| s.to_string()),
            rules: t.7.to_string(),
            score: t.8,
            glossary: t
                .9
                .iter()
                .map(|g| match g {
                    yomichanrs_importer::structured_content::TermGlossaryGroupType::Content(c) => {
                        yomichanrs_importer::structured_content::TermGlossaryGroupType::Content(
                            yomichanrs_importer::structured_content::TermGlossaryContentGroup {
                                html: c.html.clone(),
                            },
                        )
                    }
                    yomichanrs_importer::structured_content::TermGlossaryGroupType::Deinflection(
                        d,
                    ) => {
                        yomichanrs_importer::structured_content::TermGlossaryGroupType::Deinflection(
                            yomichanrs_importer::structured_content::TermGlossaryDeinflection {
                                form_of: d.form_of.clone(),
                                rules: d.rules.clone(),
                            },
                        )
                    }
                })
                .collect(),
            sequence: t.10,
            term_tags: t.11.as_ref().map(|s| s.to_string()),
            dictionary: t.12.clone(),
            file_path: t.13.clone(),
        };
        let blob = native_model::encode(&entry).expect("encode term");
        encoded_bytes += blob.len();
    }
    let encode_sample_dur = encode_start.elapsed();
    let est_full_encode_ms = if sample_len == 0 {
        0.0
    } else {
        encode_sample_dur.as_secs_f64()
            * 1000.0
            * (parsed.term_list.len() as f64 / sample_len as f64)
    };
    let avg_blob_bytes = if sample_len == 0 {
        0.0
    } else {
        encoded_bytes as f64 / sample_len as f64
    };

    let total_rows = parsed.term_list.len()
        + parsed.term_meta_list.len()
        + parsed.kanji_list.len()
        + parsed.kanji_meta_list.len()
        + parsed.tag_list.len();
    println!(
        "  Stage 1 (importer: unzip+JSON+HTML): {:>8.1} ms | terms={} meta={} kanji={} kmeta={} tags={} ({:.0} rows/s, {:.1} raw MB/s, avg blob {:.0} B)",
        s1_dur.as_secs_f64() * 1000.0,
        parsed.term_list.len(),
        parsed.term_meta_list.len(),
        parsed.kanji_list.len(),
        parsed.kanji_meta_list.len(),
        parsed.tag_list.len(),
        total_rows as f64 / s1_dur.as_secs_f64(),
        stats.uncompressed_mb / s1_dur.as_secs_f64(),
        avg_blob_bytes,
    );
    if est_full_encode_ms > 0.0 {
        println!(
            "  Est. single-thread postcard encode:  {:>8.1} ms (total term blobs ~{:.1} MB)",
            est_full_encode_ms,
            (avg_blob_bytes * parsed.term_list.len() as f64) / (1024.0 * 1024.0)
        );
    }
    drop(parsed);

    // Stage 2a: full end-to-end import into real on-disk .ycd SQLite file
    let tmp_ycd = std::env::temp_dir().join(format!(
        "import_bench_{}_{}.ycd",
        std::process::id(),
        name.replace(['/', ' '], "_")
    ));
    remove_ycd(&tmp_ycd);

    let disk_db = Arc::new(DictionaryDatabase::try_new(&tmp_ycd).expect("open disk ycd"));
    let disk_opts = YomichanOptions::new();
    let disk_prof = disk_opts.get_current_profile().unwrap();
    let disk_start = Instant::now();
    if let Err(e) = import_dictionary(zip_path, disk_db.clone(), disk_prof) {
        println!("  Stage 2 (disk) ERROR: {e}");
        drop(disk_db);
        remove_ycd(&tmp_ycd);
        return;
    }
    let disk_total = disk_start.elapsed();
    let ycd_mb = dir_or_file_size_mb(&tmp_ycd);
    drop(disk_db);
    remove_ycd(&tmp_ycd);

    // Stage 2b: full end-to-end import into :memory: SQLite DB
    let mem_db = Arc::new(DictionaryDatabase::try_new(":memory:").expect("open :memory: ycd"));
    let mem_opts = YomichanOptions::new();
    let mem_prof = mem_opts.get_current_profile().unwrap();
    let mem_start = Instant::now();
    import_dictionary(zip_path, mem_db, mem_prof).expect("memory import_dictionary");
    let mem_total = mem_start.elapsed();

    let disk_db_stage = disk_total.saturating_sub(s1_dur);
    let mem_db_stage = mem_total.saturating_sub(s1_dur);
    let file_skew_ms = disk_total.as_secs_f64() * 1000.0 - mem_total.as_secs_f64() * 1000.0;

    println!(
        "  Stage 2 (disk   .ycd full import):   {:>8.1} ms | est. postcard+SQLite={:>8.1} ms | .ycd={:.2} MB",
        disk_total.as_secs_f64() * 1000.0,
        disk_db_stage.as_secs_f64() * 1000.0,
        ycd_mb,
    );
    println!(
        "  Stage 2 (:memory:   full import):    {:>8.1} ms | est. postcard+SQLite={:>8.1} ms | disk-vs-mem delta={:+.1} ms ({:.1}%)",
        mem_total.as_secs_f64() * 1000.0,
        mem_db_stage.as_secs_f64() * 1000.0,
        file_skew_ms,
        if mem_total.as_secs_f64() > 0.0 {
            (file_skew_ms / (disk_total.as_secs_f64() * 1000.0)) * 100.0
        } else {
            0.0
        }
    );
}

fn verify_live_lookup(paths: &[PathBuf]) {
    let tmp_ycd = std::env::temp_dir().join(format!(
        "yomichan_verify_lookup_{}.ycd",
        std::process::id()
    ));
    remove_ycd(&tmp_ycd);

    let ycd = yomichan_rs::Yomichan::new(&tmp_ycd).expect("open verify ycd");
    let t0 = Instant::now();
    ycd.import_dictionaries(paths)
        .expect("import_dictionaries failed");
    let import_elapsed = t0.elapsed();
    ycd.set_language("ja").expect("set_language");

    let query = "食べさせられたくなかった";
    let seg = ycd
        .search_first(query)
        .expect("search_first failed")
        .expect("expected search_first segment match for JMdict");

    assert!(
        !seg.entries.is_empty(),
        "expected dictionary entries for `{query}`"
    );
    let first = &seg.entries[0];
    let first_html = first
        .definitions
        .iter()
        .flat_map(|d| d.html_entries())
        .next()
        .unwrap_or("");
    assert!(
        !first_html.is_empty(),
        "expected non-empty rendered HTML definition"
    );
    if paths
        .iter()
        .any(|p| p.to_string_lossy().contains("Freq_Aozora_Bunko"))
    {
        let freqs = ycd.get_frequencies("見").expect("get_frequencies failed");
        assert!(
            !freqs.is_empty(),
            "expected frequency metadata from Freq_Aozora_Bunko for `見`"
        );
    }

    println!(
        "\n=== Live Lookup Verification ({} archives, multi-dict import {:.1} ms) ===",
        paths.len(),
        import_elapsed.as_secs_f64() * 1000.0
    );
    println!(
        "  query=`{query}` -> matched=`{}` | entries={} | defs={} | freqs={} | first_html=`{}`",
        seg.text,
        seg.entries.len(),
        first.definitions.len(),
        first.frequencies.len(),
        first_html
    );

    drop(ycd);
    remove_ycd(&tmp_ycd);
}

fn main() {
    let mut verify_lookup = false;
    let mut paths: Vec<PathBuf> = Vec::new();
    for arg in std::env::args_os().skip(1) {
        if arg == "--verify-lookup" {
            verify_lookup = true;
        } else {
            paths.push(PathBuf::from(arg));
        }
    }
    if paths.is_empty() {
        let bench_dir = Path::new("/tmp/yomichan_import_bench");
        if bench_dir.is_dir() {
            if let Ok(rd) = fs::read_dir(bench_dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("zip") {
                        paths.push(p);
                    }
                }
            }
        }
        let local_zip = Path::new("yomichan_rs/tests/test_dicts/kotobankesjp.zip");
        if local_zip.exists() {
            paths.push(local_zip.to_path_buf());
        }
    }
    paths.sort();

    if paths.is_empty() {
        eprintln!("No dictionary .zip files passed or found.");
        std::process::exit(1);
    }

    for path in &paths {
        bench_single_zip(path);
    }

    if verify_lookup {
        verify_live_lookup(&paths);
    }
}
