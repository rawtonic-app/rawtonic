//! `rawtonic search-bench`: the library search on a synthetic library
//! (G37's 50k-photograph budget). Builds a session of tiny files in a
//! temporary folder with varied capture facts, ratings, labels, flags,
//! keywords and edits (AI Denoise, AI selections, removals and the model
//! that filled them, a file's digital source type: N5), registers them as
//! the app does (planned, then inserted in batches), then times typical
//! searches, value lists, smart album counts and indexing the AI facts of a
//! library made before they were indexed. Measures the catalog only: no
//! IPC, no grid rendering.
use anyhow::{Context, Result};
use rawtonic_catalog::{CaptureFacts, Contents, Library, Mode, Rule, query::FACETS};
use rawtonic_metadata::Metadata;
use serde_json::{Value, json};
use std::time::Instant;

/// Deterministic numbers without a dependency (xorshift64).
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const CAMERAS: &[(&str, &str)] = &[
    ("SONY", "ILCE-7RM4"),
    ("SONY", "ILCE-7M3"),
    ("SONY", "ILCE-1"),
    ("Canon", "Canon EOS R5"),
    ("Canon", "Canon EOS R6"),
    ("Canon", "Canon EOS 5D Mark IV"),
    ("NIKON CORPORATION", "NIKON Z 7"),
    ("NIKON CORPORATION", "NIKON Z 8"),
    ("NIKON CORPORATION", "NIKON D850"),
    ("FUJIFILM", "X-T4"),
    ("FUJIFILM", "GFX 100S"),
    ("OM Digital Solutions", "OM-1"),
    ("Panasonic", "DC-S5"),
    ("LEICA CAMERA AG", "LEICA Q2"),
    ("Apple", "iPhone 15 Pro"),
];
const LENSES: &[&str] = &[
    "FE 24-70mm F2.8 GM II",
    "FE 85mm F1.4 GM",
    "FE 70-200mm F2.8 GM OSS II",
    "FE 16-35mm F2.8 GM",
    "RF24-70mm F2.8 L IS USM",
    "RF85mm F1.2 L USM",
    "RF100-500mm F4.5-7.1 L IS USM",
    "NIKKOR Z 24-70mm f/2.8 S",
    "NIKKOR Z 50mm f/1.8 S",
    "XF16-55mmF2.8 R LM WR",
    "GF110mmF2 R LM WR",
    "M.12-40mm F2.8 PRO",
    "LUMIX S 20-60/F3.5-5.6",
    "SUMMILUX 1:1.7/28 ASPH.",
];
const ISOS: &[u32] = &[64, 100, 160, 200, 400, 800, 1600, 3200, 6400, 12800, 25600];
const APERTURES: &[f64] = &[1.2, 1.4, 1.8, 2.0, 2.8, 4.0, 5.6, 8.0, 11.0, 16.0];
const EXPOSURES: &[(u32, u32)] = &[
    (1, 8000),
    (1, 2000),
    (1, 500),
    (1, 250),
    (1, 125),
    (1, 60),
    (1, 15),
    (1, 2),
    (2, 1),
    (30, 1),
];
const LABELS: &[&str] = {
    use rawtonic_metadata::labels::LABELS as L;
    &["", "", "", L[0], L[1], L[2], L[3], L[4]]
};

fn vocabulary() -> Vec<String> {
    let base = [
        "wedding",
        "bride",
        "groom",
        "portrait",
        "landscape",
        "mountain",
        "beach",
        "city",
        "night",
        "family",
        "children",
        "dog",
        "cat",
        "street",
        "architecture",
        "food",
        "travel",
        "concert",
        "sport",
        "football",
        "studio",
        "product",
        "fashion",
        "macro",
        "flower",
        "bird",
        "wildlife",
        "sunset",
        "snow",
        "forest",
    ];
    // 300 keywords: the base words and numbered client/place names.
    let mut words: Vec<String> = base.iter().map(|w| w.to_string()).collect();
    words.extend((0..270).map(|i| format!("client {i:03}")));
    words
}

/// An editor state as the app saves it: the adjustments every edit carries
/// (~3 KB) and, for some photographs, AI Denoise (30 %), an AI selection
/// (10 %, 1 % pasted and not detected yet) and a removal (5 %, its model:
/// Moebius, MI-GAN or not recorded).
fn edit(numbers: &mut Numbers) -> Value {
    let mut adjustments = serde_json::Map::new();
    for (i, key) in (0..120).map(|i| (i, format!("adjustment{i:03}"))) {
        adjustments.insert(key, json!(f64::from(i) * 0.25));
    }
    if numbers.below(10) < 3 {
        adjustments.insert("aiDenoise".into(), json!(50));
        adjustments.insert("aiDenoiseVersion".into(), json!(1 + numbers.below(3)));
    }
    if numbers.below(10) == 0 {
        let pending = numbers.below(10) == 0;
        let parameters = if pending {
            json!({"detectPending": true})
        } else {
            json!({"maskDataBase64": "rawtonic-blob:sha256:0"})
        };
        adjustments.insert(
            "masks".into(),
            json!([{"name": "Sky", "visible": true, "subMasks": [{"type": "ai-sky", "visible": true, "parameters": parameters}]}]),
        );
    }
    if numbers.below(20) == 0 {
        let model = ["moebius", "mi-gan", ""][numbers.below(3)];
        adjustments.insert(
            "aiPatches".into(),
            json!([{"id": "p", "visible": true, "subMasks": [{"type": "brush"}],
                "patchData": {"color": "rawtonic-blob:sha256:1", "model": model}}]),
        );
    }
    json!({"version": 1, "rating": 0, "tags": [], "adjustments": adjustments})
}

/// A synthetic photograph `i`: its folder and file name, facts, metadata.
fn photograph(i: u32, numbers: &mut Numbers, words: &[String]) -> (String, CaptureFacts, Metadata) {
    let day = i / 100; // 100 photographs a day, one folder a day
    let date = jiff::civil::date(2023, 1, 1)
        .checked_add(jiff::Span::new().days(i64::from(day)))
        .unwrap();
    let (make, model) = CAMERAS[numbers.below(CAMERAS.len())];
    let jpeg = numbers.below(10) == 0;
    let name = format!(
        "{}/DSC{:05}.{}",
        date.strftime("%Y-%m-%d"),
        i % 100_000,
        if jpeg { "JPG" } else { "ARW" }
    );
    let (n, d) = EXPOSURES[numbers.below(EXPOSURES.len())];
    let facts = CaptureFacts {
        captured: Some(format!(
            "{} {:02}:{:02}:{:02}",
            date.strftime("%Y-%m-%d"),
            8 + i % 12,
            i % 60,
            (i * 7) % 60
        )),
        make: Some(make.into()),
        model: Some(model.into()),
        lens: Some(LENSES[numbers.below(LENSES.len())].into()),
        focal_length: Some(
            [14.0, 24.0, 35.0, 50.0, 85.0, 105.0, 135.0, 200.0, 400.0][numbers.below(9)],
        ),
        aperture: Some(APERTURES[numbers.below(APERTURES.len())]),
        iso: Some(ISOS[numbers.below(ISOS.len())]),
        exposure: Some(f64::from(n) / f64::from(d)),
        // One JPEG in ten states it was generated.
        source_type: (jpeg && numbers.below(10) == 0).then(|| {
            "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia".into()
        }),
        camera_rating: None,
        ..CaptureFacts::default()
    };
    let metadata = Metadata {
        rating: [0, 0, 0, 1, 2, 3, 3, 4, 5][numbers.below(9)],
        label: LABELS[numbers.below(LABELS.len())].into(),
        flag: [0, 0, 0, 1, -1][numbers.below(5)],
        keywords: (0..numbers.below(7))
            .map(|_| words[numbers.below(words.len())].clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        ..Metadata::default()
    };
    (name, facts, metadata)
}

/// Minimum, median, 95th percentile and maximum of `iterations` runs of `work`, in
/// milliseconds, and what the last run returned.
fn time<T, E>(iterations: u32, mut work: impl FnMut() -> Result<T, E>) -> Result<(Value, T)>
where
    anyhow::Error: From<E>,
{
    let mut timings = Vec::new();
    let mut last = None;
    for _ in 0..iterations {
        let now = Instant::now();
        last = Some(work()?);
        timings.push(now.elapsed().as_secs_f64() * 1000.0);
    }
    timings.sort_by(f64::total_cmp);
    let p95 = timings[((timings.len() - 1) as f64 * 0.95).ceil() as usize];
    let round = |v: f64| (v * 100.0).round() / 100.0;
    Ok((
        json!({"min": round(timings[0]), "median": round(timings[timings.len() / 2]), "p95": round(p95), "max": round(*timings.last().unwrap())}),
        last.context("No runs")?,
    ))
}

fn rule(value: Value) -> Rule {
    serde_json::from_value(value).expect("benchmark rules are valid")
}

pub fn run(photos: u32, iterations: u32, keep: Option<&std::path::Path>) -> Result<()> {
    anyhow::ensure!(
        (1_000..=500_000).contains(&photos),
        "Use 1000–500000 photos"
    );
    anyhow::ensure!((3..=1000).contains(&iterations), "Use 3–1000 iterations");
    let temp = tempfile::tempdir()?;
    // A kept library goes into a folder this run creates (claimed with
    // `create_dir`, which fails when it exists): never into one that holds
    // anything.
    let directory = match keep {
        Some(folder) => {
            std::fs::create_dir(folder)
                .with_context(|| format!("{} must be a new folder", folder.display()))?;
            folder.to_path_buf()
        }
        None => temp.path().join("Bench"),
    };
    let lib = Library::create(&directory, "Search benchmark", Mode::Session)?;
    let capture = directory.join("Capture");
    let words = vocabulary();
    let mut numbers = Numbers(0x9E37_79B9_7F4A_7C15);

    let started = Instant::now();
    let mut batch = Vec::new();
    for i in 0..photos {
        let (name, facts, metadata) = photograph(i, &mut numbers, &words);
        let path = capture.join(&name);
        let folder = path.parent().context("A photograph's folder")?;
        std::fs::create_dir_all(folder)?;
        // Published without replacing anything (fails if the name exists).
        let mut temp = tempfile::NamedTempFile::new_in(folder)?;
        std::io::Write::write_all(&mut temp, &i.to_le_bytes())?;
        rawtonic_fs::no_clobber::persist(temp, &path)?;
        let contents = Contents {
            metadata: Some(metadata),
            editor_state: Some(edit(&mut numbers)),
            ..Contents::default()
        };
        batch.push(lib.plan_add(&path, contents)?.with_facts(facts));
        if batch.len() == 5_000 {
            lib.insert_planned(std::mem::take(&mut batch))?;
        }
    }
    lib.insert_planned(batch)?;
    // One virtual copy per 100 photographs (500 of 50,000), with ratings
    // and keywords of their own: the value lists count copies as items.
    let ids = lib.search_ids(&Rule::everything())?;
    for (n, id) in ids.iter().step_by(100).enumerate() {
        let tags: Vec<String> = (0..n % 4)
            .map(|k| format!("user:{}", words[(n * 7 + k) % words.len()]))
            .collect();
        lib.save_copy_state(
            id,
            &format!("b{n:05x}"),
            &json!({"rating": n % 6, "tags": tags, "adjustments": {}}),
        )?;
    }
    let build_s = started.elapsed().as_secs_f64();

    // Eleven smart albums of the kinds photographers keep.
    let smart_rules = [
        json!({"field":"rating","op":"ge","value":4}),
        json!({"field":"flag","op":"is","value":"picked"}),
        json!({"field":"keyword","op":"is","value":"wedding"}),
        json!({"field":"captureDate","op":"inLast","value":{"amount":30,"unit":"days"}}),
        json!({"combine":"all","rules":[{"field":"camera","op":"is","value":"ILCE-7RM4"},{"field":"iso","op":"ge","value":3200}]}),
        json!({"combine":"all","rules":[{"field":"lens","op":"contains","value":"85mm"},{"field":"aperture","op":"le","value":1.8}]}),
        json!({"field":"label","op":"is","value":["red","yellow"]}),
        json!({"combine":"any","rules":[{"field":"keyword","op":"is","value":"bride"},{"field":"keyword","op":"is","value":"groom"}]}),
        json!({"field":"fileType","op":"is","value":"jpeg"}),
        json!({"combine":"all","rules":[{"field":"captureDate","op":"between","value":["2023-06-01","2023-08-31"]},{"combine":"none","rules":[{"field":"flag","op":"is","value":"rejected"}]}]}),
        json!({"combine":"any","rules":[{"field":"ai","op":"is","value":"generated"},{"field":"sourceType","op":"is","value":["trainedAlgorithmicMedia","compositeWithTrainedAlgorithmicMedia"]}]}),
    ];
    for (i, rules) in smart_rules.iter().enumerate() {
        lib.create_smart_collection(&format!("Smart {i}"), None, &rule(rules.clone()))?;
    }
    drop(lib);

    let mut results = serde_json::Map::new();
    let (open, lib) = time(iterations, || Library::open(&directory))?;
    results.insert("open_library".into(), open);
    let folder = capture.join("2023-03-15");
    let searches = [
        ("all_paths", json!({"combine":"all","rules":[]})),
        (
            "text_keyword",
            json!({"field":"text","op":"contains","value":"wedding"}),
        ),
        (
            "text_filename_part",
            json!({"field":"text","op":"contains","value":"0123"}),
        ),
        (
            "text_short_word",
            json!({"field":"text","op":"contains","value":"Z 8"}),
        ),
        (
            "text_two_words",
            json!({"field":"text","op":"contains","value":"bride 85mm"}),
        ),
        (
            "camera_and_iso",
            json!({"combine":"all","rules":[{"field":"camera","op":"is","value":"ILCE-7RM4"},{"field":"iso","op":"ge","value":1600}]}),
        ),
        (
            "rating_flag_label",
            json!({"combine":"all","rules":[{"field":"rating","op":"ge","value":3},{"field":"flag","op":"is","value":"picked"},{"field":"label","op":"is","value":"red"}]}),
        ),
        (
            "nested_any_none",
            json!({"combine":"all","rules":[
            {"combine":"any","rules":[{"field":"make","op":"is","value":"Canon"},{"field":"lens","op":"startsWith","value":"FE"}]},
            {"combine":"none","rules":[{"field":"keyword","op":"is","value":"client 007"},{"field":"rating","op":"is","value":0}]},
            {"field":"captureDate","op":"between","value":["2023-01-01","2023-12-31"]}]}),
        ),
        (
            "folder_scope_text",
            json!({"combine":"all","rules":[{"field":"folder","op":"contains","value":folder.to_string_lossy()},{"field":"text","op":"contains","value":"DSC"}]}),
        ),
        (
            "ai_generated",
            json!({"field":"ai","op":"is","value":"generated"}),
        ),
        (
            "ai_moebius_or_migan",
            json!({"field":"ai","op":"is","value":["fillMoebius","fillMiGan"]}),
        ),
        (
            "ai_waiting_or_older",
            json!({"field":"ai","op":"is","value":["pendingDetection","missingFill","olderDenoise"]}),
        ),
        ("ai_none", json!({"field":"ai","op":"empty"})),
        (
            "ai_denoise_and_camera",
            json!({"combine":"all","rules":[{"field":"ai","op":"is","value":"aiDenoise"},{"field":"camera","op":"is","value":"ILCE-7RM4"}]}),
        ),
        (
            "source_type_generated",
            json!({"field":"sourceType","op":"is","value":"trainedAlgorithmicMedia"}),
        ),
    ];
    let mut matched = serde_json::Map::new();
    for (name, value) in searches {
        let search = rule(value);
        let (timing, paths) = time(iterations, || lib.search(&search))?;
        results.insert(name.into(), timing);
        matched.insert(name.into(), json!(paths.len()));
    }
    let everything = Rule::everything();
    let (facets, values) = time(iterations, || lib.facets(&everything, FACETS))?;
    results.insert("facets_all_fields".into(), facets);
    let one_camera = rule(json!({"field":"camera","op":"is","value":"ILCE-7RM4"}));
    let (scoped, _) = time(iterations, || lib.facets(&one_camera, FACETS))?;
    results.insert("facets_within_camera".into(), scoped);
    let (ai_list, _) = time(iterations, || {
        lib.facets(&everything, &[rawtonic_catalog::Field::Ai])
    })?;
    results.insert("facets_ai_only".into(), ai_list);
    // The keyword list alone (the Keyword List tool asks for it after every
    // catalog change).
    let (keyword_list, _) = time(iterations, || {
        lib.facets(&everything, &[rawtonic_catalog::Field::Keyword])
    })?;
    results.insert("facets_keyword_only".into(), keyword_list);
    // The Library's metadata browser (G35): its default columns (capture
    // date, camera, lens, keyword) as the app asks for them. Each column
    // counts within the other columns' choices, so a click re-counts only
    // the columns whose rule changed (the clicked column keeps its counts,
    // `StudioMetadataFilter`); `session_facets` counts the columns of one
    // rule in one scan.
    use rawtonic_catalog::Field;
    let browser = |requests: &[(Rule, Vec<Field>)]| -> Result<usize> {
        let mut values = 0;
        for (rule, fields) in requests {
            values += lib
                .facets(rule, fields)?
                .values()
                .map(Vec::len)
                .sum::<usize>();
        }
        Ok(values)
    };
    // Opened (or after a catalog write, or the last choice taken back):
    // every column within the base rules.
    let columns = vec![
        Field::CaptureDate,
        Field::Camera,
        Field::Lens,
        Field::Keyword,
    ];
    let (opened, _) = time(iterations, || {
        browser(&[(everything.clone(), columns.clone())])
    })?;
    results.insert("browser_columns_open".into(), opened);
    // A click on a camera: the other three count within it.
    let camera = json!({"field":"camera","op":"is","value":"ILCE-7RM4"});
    let (clicked, _) = time(iterations, || {
        browser(&[(
            rule(camera.clone()),
            vec![Field::CaptureDate, Field::Lens, Field::Keyword],
        )])
    })?;
    results.insert("browser_columns_after_camera_click".into(), clicked);
    // Then a day, with the search box and a rating filter active: the date
    // column keeps its counts; camera within the day, lens and keyword
    // within camera and day.
    let day = json!({"field":"captureDate","op":"is","value":"2023-11-07"});
    let others = [
        json!({"field":"text","op":"contains","value":"DSC"}),
        json!({"field":"rating","op":"ge","value":4}),
    ];
    let with = |chosen: &[&Value]| {
        let mut rules: Vec<Value> = others.to_vec();
        rules.extend(chosen.iter().map(|v| (*v).clone()));
        rule(json!({"combine":"all","rules":rules}))
    };
    let (narrowed, _) = time(iterations, || {
        browser(&[
            (with(&[&day]), vec![Field::Camera]),
            (with(&[&camera, &day]), vec![Field::Lens, Field::Keyword]),
        ])
    })?;
    results.insert(
        "browser_columns_after_day_click_with_text_and_rating".into(),
        narrowed,
    );
    // The camera taken back while the day stays: date within the filters,
    // lens and keyword within the day (camera's own rule is unchanged).
    let (unchosen, _) = time(iterations, || {
        browser(&[
            (with(&[]), vec![Field::CaptureDate]),
            (with(&[&day]), vec![Field::Lens, Field::Keyword]),
        ])
    })?;
    results.insert("browser_columns_after_camera_taken_back".into(), unchosen);
    let (albums, listed) = time(iterations, || lib.collections())?;
    results.insert("albums_with_11_smart_counts".into(), albums);
    // One metadata write with the keyword index kept by its triggers.
    let first = lib
        .search_ids(&everything)?
        .into_iter()
        .next()
        .context("No photographs")?;
    let mut meta = lib.metadata(&first)?;
    let (write, _) = time(iterations, || {
        meta.keywords.push("benchmark".into());
        lib.set_metadata(&first, &meta)
    })?;
    results.insert("metadata_write_with_keywords".into(), write);
    // An edit saved: its recipe and the version's AI facts (the trigger
    // parses it), alternating with and without a removal.
    let mut with_removal = false;
    let (save, _) = time(iterations, || {
        with_removal = !with_removal;
        let mut state = edit(&mut Numbers(7));
        if with_removal {
            state["adjustments"]["aiPatches"] = json!([{"visible": true,
                "patchData": {"color": "x", "model": "moebius"}}]);
        }
        lib.save_editor_state(&first, &state)
    })?;
    results.insert("edit_save_with_ai_index".into(), save);

    // Roll back only after query measurements: schema 16 has no source
    // types, so rolling back earlier would erase the seeded provenance
    // and time a source-type search that matches nothing.
    drop(lib);
    // A library made before AI facts were indexed (schema 16), opened: its
    // versions are indexed from their recipes, once.
    let index_old = {
        let db =
            rusqlite::Connection::open(directory.join(rawtonic_catalog::layout::SESSION_DATABASE))?;
        db.execute_batch(
            "DROP TRIGGER versions_ai_facts_ai; DROP TRIGGER versions_ai_facts_au;
             DROP TRIGGER recipes_ai_facts_au; DROP INDEX versions_ai_facts;
             ALTER TABLE versions DROP COLUMN ai_facts; ALTER TABLE assets DROP COLUMN source_type;
             PRAGMA user_version=16;",
        )?;
        drop(db);
        let now = Instant::now();
        drop(Library::open(&directory)?);
        now.elapsed().as_secs_f64() * 1000.0
    };
    results.insert(
        "index_ai_facts_of_schema_16_library".into(),
        json!((index_old * 100.0).round() / 100.0),
    );
    // A kept library is opened in the app. The upgrade from schema 16 just
    // timed marks the capture facts unread again (migrations 22 and 24), so
    // the app's background pass would read the tiny files as photographs
    // without EXIF and drop the facts set here: they count as read.
    if keep.is_some() {
        rusqlite::Connection::open(directory.join(rawtonic_catalog::layout::SESSION_DATABASE))?
            .execute("UPDATE assets SET facts_read=1", [])?;
    }

    crate::print(json!({
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "fixture": format!("synthetic session, {photos} photographs + one virtual copy per 100 ({} cameras, {} lenses, {} keywords, 100 per folder), SQLite WAL FULL, warm page cache", CAMERAS.len(), LENSES.len(), words.len()),
        "build_seconds": (build_s * 10.0).round() / 10.0,
        "iterations": iterations,
        "ms": results,
        "matches": matched,
        "facet_values": values.iter().map(|(field, v)| (format!("{field:?}"), v.len())).collect::<std::collections::BTreeMap<_, _>>(),
        "smart_album_counts": listed.iter().map(|c| c.count).collect::<Vec<_>>(),
        "covers": "catalog queries in one process, returning paths",
        "not_covered": "IPC to the webview, grid filtering and rendering (measured separately in the app)",
    }))
}
