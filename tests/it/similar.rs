//! End-to-end integration tests for Wave 8 Stream A:
//! Visual Similarity & Near-Duplicate Deduplication over `tiled_dhash`.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

use crate::common::{Run, TempHome as BaseTempHome, run_command};
use fatfish::appshot::webp::synthetic_webp_vp8l;
use fatfish::appshot::{APPSHOT_WEBP_PROJECTION, PreparedAppshot, TiledDhash, encode_base64};
use fatfish::clock::ManualClock;
use fatfish::engine::similar::distance_between;
use fatfish::engine::similar::synthetic::{
    CheckoutOpts, EditorOpts, LIGHT, PairClass, calibration_pairs, render_checkout, render_editor,
};
use fatfish::engine::{
    AppshotStore, Brief, DEFAULT_SIMILAR_DISTANCE, Engine, NEAR_DUPLICATE_DISTANCE, Paths, Reader,
    Reads, SimilarQuery,
};
use fatfish::ids::Feeder;
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

struct SimilarHome(BaseTempHome);

impl SimilarHome {
    fn new(tag: &str) -> Self {
        Self(BaseTempHome::new(&format!("similar-{tag}")))
    }

    fn home_dir(&self) -> PathBuf {
        self.0.home()
    }

    fn run(&self, args: &[&str], stdin: &str) -> Run {
        self.run_mode(args, stdin, false)
    }

    fn run_tty(&self, args: &[&str], stdin: &str) -> Run {
        self.run_mode(args, stdin, true)
    }

    fn run_mode(&self, args: &[&str], stdin: &str, tty: bool) -> Run {
        let mut cmd = self.0.command();
        cmd.arg("--home")
            .arg(self.home_dir())
            .args(args)
            .env_clear()
            .env("HOME", self.0.root())
            .env("PATH", "/usr/bin:/bin")
            .env("TZ", "UTC");
        run_command(cmd, stdin, tty)
    }

    fn init_with_sources(&self) {
        assert_eq!(self.run(&["init"], "").code, 0);
        assert_eq!(self.run(&["source", "enable", "notes"], "").code, 0);
        assert_eq!(
            self.run(&["source", "enable", "window", "--images"], "")
                .code,
            0
        );
    }

    fn capture_with_dhash(&self, app: &str, title: &str, body: &str, dhash: TiledDhash) -> Value {
        let webp = synthetic_webp_vp8l(160, 100);
        let payload = json!({
            "v": 1,
            "app": app,
            "bundle": format!("dev.synthetic.{}", app.to_ascii_lowercase()),
            "window_title": title,
            "ax_text": format!("{title}\n{body}"),
            "image": {
                "mime_type": "image/webp",
                "data_base64": encode_base64(&webp),
                "original_width": 1568,
                "original_height": 1045,
                "tiled_dhash_base64": encode_base64(&dhash.to_bytes()),
            },
            "ocr": {
                "v": 1,
                "engine": "vn-text/3",
                "status": "ok",
                "lines": []
            }
        })
        .to_string();
        let r = self.run(&["capture", "--image"], &payload);
        assert_eq!(r.code, 0, "{r:?}");
        r.first_json()
    }
}

fn synthetic_prepared_appshot(
    locator: &str,
    text: &str,
    dhash: TiledDhash,
    seed: u32,
) -> PreparedAppshot {
    // Vary stored dimensions slightly so each test item produces a unique image payload.
    let w = 160 + (seed % 32);
    let h = 100 + (seed % 16);
    let webp = synthetic_webp_vp8l(w, h);
    PreparedAppshot {
        locator: locator.to_owned(),
        reference: None,
        text: Zeroizing::new(text.to_owned()),
        mime_type: "image/webp",
        projection_version: APPSHOT_WEBP_PROJECTION,
        image_bytes: Zeroizing::new(webp),
        original_width: 1568,
        original_height: 1045,
        stored_width: w,
        stored_height: h,
        pixels_per_unit: 2.0,
        opaque_masks: Vec::new(),
        tiled_dhash: Some(dhash),
        pinned: false,
    }
}

fn unix_ns(rfc: &str) -> u64 {
    let t = OffsetDateTime::parse(rfc, &Rfc3339).unwrap();
    u64::try_from(t.unix_timestamp_nanos()).unwrap()
}

/// Calibration gate: >= 0.95 precision and >= 0.95 recall for both near-duplicate
/// detection and visual similarity retrieval on deterministic 1568x1045 synthetic UI pairs.
#[test]
fn calibration_thresholds_meet_95_percent_precision_and_recall() {
    let pairs = calibration_pairs();
    assert!(pairs.len() >= 30);

    let (mut nd_tp, mut nd_fp, mut nd_fn) = (0usize, 0usize, 0usize);
    let (mut sim_tp, mut sim_fp, mut sim_fn) = (0usize, 0usize, 0usize);

    for pair in &pairs {
        let vd = distance_between(&pair.a, &pair.b);
        match (
            pair.class == PairClass::NearDuplicate,
            vd.distance <= NEAR_DUPLICATE_DISTANCE,
        ) {
            (true, true) => nd_tp += 1,
            (false, true) => nd_fp += 1,
            (true, false) => nd_fn += 1,
            (false, false) => {}
        }
        match (
            pair.class != PairClass::Distinct,
            vd.distance <= DEFAULT_SIMILAR_DISTANCE,
        ) {
            (true, true) => sim_tp += 1,
            (false, true) => sim_fp += 1,
            (true, false) => sim_fn += 1,
            (false, false) => {}
        }
    }

    let nd_prec = nd_tp as f64 / (nd_tp + nd_fp) as f64;
    let nd_rec = nd_tp as f64 / (nd_tp + nd_fn) as f64;
    let sim_prec = sim_tp as f64 / (sim_tp + sim_fp) as f64;
    let sim_rec = sim_tp as f64 / (sim_tp + sim_fn) as f64;
    assert!(
        nd_prec >= 0.95 && nd_rec >= 0.95,
        "near-dup precision={nd_prec:.3} recall={nd_rec:.3} (TP={nd_tp} FP={nd_fp} FN={nd_fn})"
    );
    assert!(
        sim_prec >= 0.95 && sim_rec >= 0.95,
        "similar precision={sim_prec:.3} recall={sim_rec:.3} (TP={sim_tp} FP={sim_fp} FN={sim_fn})"
    );

    // Explicit sanity checks on iconic UI transformations.
    let ed_base = render_editor(EditorOpts::default()).dhash();
    let ed_caret = render_editor(EditorOpts {
        caret_on: true,
        ..Default::default()
    })
    .dhash();
    let ed_scroll = render_editor(EditorOpts {
        scroll_lines: 1,
        ..Default::default()
    })
    .dhash();
    let ed_light = render_editor(EditorOpts {
        pal: LIGHT,
        ..Default::default()
    })
    .dhash();
    let ck_base = render_checkout(CheckoutOpts::default()).dhash();

    assert!(ed_base.normalized_distance(&ed_caret) <= NEAR_DUPLICATE_DISTANCE);
    let scroll_d = ed_base.normalized_distance(&ed_scroll);
    assert!(scroll_d > NEAR_DUPLICATE_DISTANCE && scroll_d <= DEFAULT_SIMILAR_DISTANCE);
    assert!(ed_base.normalized_distance(&ed_light) > DEFAULT_SIMILAR_DISTANCE);
    assert!(ed_base.normalized_distance(&ck_base) > DEFAULT_SIMILAR_DISTANCE);
}

/// CLI `fatfish similar --id`: JSONL, TTY, ordering, `--limit`, `--max-distance`, `--since`,
/// exit 1 on empty, and clean error codes (`not_found`, `image_not_found`, `usage`).
#[test]
fn cli_similar_json_tty_filters_errors_and_exit_codes() {
    let home = SimilarHome::new("cli");
    home.init_with_sources();

    let ed_base = render_editor(EditorOpts::default()).dhash();
    let ed_edit = render_editor(EditorOpts {
        edit_line: Some(12),
        ..Default::default()
    })
    .dhash();
    let ed_panel = render_editor(EditorOpts {
        right_panel_open: true,
        ..Default::default()
    })
    .dhash();
    let ed_scroll = render_editor(EditorOpts {
        scroll_lines: 1,
        ..Default::default()
    })
    .dhash();
    let ck_base = render_checkout(CheckoutOpts::default()).dhash();

    let base_id = home.capture_with_dhash(
        "Editor",
        "main.rs — Editor",
        "fn main() base frame",
        ed_base,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let edit_id = home.capture_with_dhash(
        "Editor",
        "main.rs — Editor",
        "fn main() 1-line edit",
        ed_edit,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let panel_id = home.capture_with_dhash(
        "Editor",
        "main.rs — Inspector",
        "inspector panel toggled open",
        ed_panel,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let scroll_id = home.capture_with_dhash(
        "Editor",
        "main.rs — Scrolled",
        "scrolled one line down",
        ed_scroll,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let checkout_id = home.capture_with_dhash(
        "Browser",
        "Checkout — Shop",
        "shipping form and order summary",
        ck_base,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let note_run = home.run(
        &[
            "ingest",
            "--feeder",
            "note",
            "--ref",
            "plain-note",
            "--text",
            "Plain text note with no image hash",
        ],
        "",
    );
    assert_eq!(note_run.code, 0, "{note_run:?}");
    let note_id = note_run.first_json()["id"].as_str().unwrap().to_owned();

    // JSONL default search: nearest first, excludes query item itself and distinct checkout frame.
    let res = home.run(&["similar", "--id", &base_id, "--json"], "");
    assert_eq!(res.code, 0, "{res:?}");
    let rows = res.json();
    assert_eq!(rows.len(), 3, "{rows:#?}");
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        vec![edit_id.as_str(), panel_id.as_str(), scroll_id.as_str()]
    );
    assert!(!ids.contains(&base_id.as_str()));
    assert!(!ids.contains(&checkout_id.as_str()));
    for row in &rows {
        assert_eq!(row["v"], 1);
        assert_eq!(row["feeder"], "window");
        assert_eq!(row["image"], true);
        assert!(row["at"].is_string());
        assert!(row["snippet"].is_string());
        assert!(row["distance"].as_f64().is_some());
        assert!(row["changed_tiles"].as_u64().is_some());
    }
    assert!(
        rows[0]["distance"].as_f64().unwrap() < rows[1]["distance"].as_f64().unwrap()
            && rows[1]["distance"].as_f64().unwrap() < rows[2]["distance"].as_f64().unwrap()
    );
    assert_eq!(rows[0]["changed_tiles"], 1);
    assert_eq!(rows[1]["changed_tiles"], 4);
    assert_eq!(rows[2]["changed_tiles"], 13);

    // --limit 2
    let lim = home.run(&["similar", "--id", &base_id, "--limit", "2", "--json"], "");
    assert_eq!(lim.code, 0, "{lim:?}");
    let lim_ids: Vec<String> = lim
        .json()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(lim_ids, vec![edit_id.clone(), panel_id.clone()]);

    // --max-distance 0.05 narrows to only the 1-line edit.
    let tight = home.run(
        &[
            "similar",
            "--id",
            &base_id,
            "--max-distance",
            "0.05",
            "--json",
        ],
        "",
    );
    assert_eq!(tight.code, 0, "{tight:?}");
    let tight_rows = tight.json();
    assert_eq!(tight_rows.len(), 1);
    assert_eq!(tight_rows[0]["id"], edit_id);

    // Empty result -> exit 1 with empty stdout and hint on stderr.
    let empty = home.run(
        &[
            "similar",
            "--id",
            &base_id,
            "--max-distance",
            "0.001",
            "--json",
        ],
        "",
    );
    assert_eq!(empty.code, 1, "{empty:?}");
    assert!(
        empty.out.is_empty(),
        "stdout must stay empty: {}",
        empty.out
    );
    assert!(!empty.err.trim().is_empty());

    let no_match_distinct = home.run(&["similar", "--id", &checkout_id, "--json"], "");
    assert_eq!(no_match_distinct.code, 1, "{no_match_distinct:?}");
    assert!(no_match_distinct.out.is_empty());

    // --since filter (relative and future RFC3339).
    let since_1d = home.run(
        &["similar", "--id", &base_id, "--since", "1d", "--json"],
        "",
    );
    assert_eq!(since_1d.code, 0, "{since_1d:?}");
    assert_eq!(since_1d.json().len(), 3);

    let since_future = home.run(
        &[
            "similar",
            "--id",
            &base_id,
            "--since",
            "2099-01-01T00:00:00Z",
            "--json",
        ],
        "",
    );
    assert_eq!(since_future.code, 1, "{since_future:?}");
    assert!(since_future.out.is_empty());

    // TTY output includes distance, percentage, X/16 tiles changed, locator, title, and id.
    let tty = home.run_tty(&["similar", "--id", &base_id], "");
    assert_eq!(tty.code, 0, "{tty:?}");
    let tty_lines: Vec<&str> = tty.out.lines().collect();
    assert_eq!(tty_lines.len(), 3, "{}", tty.out);
    assert!(
        tty_lines[0].contains("/16 tiles changed"),
        "{}",
        tty_lines[0]
    );
    assert!(tty_lines[0].contains('%'), "{}", tty_lines[0]);
    assert!(tty_lines[0].contains("Editor"), "{}", tty_lines[0]);
    assert!(tty_lines[0].contains(&edit_id), "{}", tty_lines[0]);
    assert!(
        tty_lines[1].contains("4/16 tiles changed"),
        "{}",
        tty_lines[1]
    );
    assert!(tty_lines[1].contains(&panel_id), "{}", tty_lines[1]);

    // Item without tiled_dhash -> image_not_found (exit 1); missing item -> not_found (exit 1).
    let no_hash = home.run(&["similar", "--id", &note_id, "--json"], "");
    assert_eq!(no_hash.code, 1, "{no_hash:?}");
    assert_eq!(no_hash.first_json()["code"], "image_not_found");

    let missing = home.run(
        &[
            "similar",
            "--id",
            "00000000-0000-4000-8000-000000000099",
            "--json",
        ],
        "",
    );
    assert_eq!(missing.code, 1, "{missing:?}");
    assert_eq!(missing.first_json()["code"], "not_found");

    // Usage validation (exit 64).
    for bad in [
        &["similar"][..],
        &["similar", "--id", &base_id, "--max-distance", "1.5"][..],
        &["similar", "--id", &base_id, "--max-distance", "-0.1"][..],
        &["similar", "--id", &base_id, "--limit", "0"][..],
        &["similar", "--id", &base_id, "--limit", "51"][..],
        &["similar", "--id", &base_id, "--since", "not-a-time"][..],
    ] {
        let r = home.run(bad, "");
        assert_eq!(r.code, 64, "args={bad:?} run={r:?}");
    }
}

/// Warm RPC `"similar"`: uses read-only `ReaderCache`, returns `[]` with `ok: true` when empty,
/// stays warm across `image_not_found` / `not_found`, and never holds `writer.lock` idle.
#[test]
fn warm_rpc_similar_is_readonly_and_handles_matches_empty_and_errors() {
    let home = SimilarHome::new("rpc");
    home.init_with_sources();

    let ed_base = render_editor(EditorOpts::default()).dhash();
    let ed_edit = render_editor(EditorOpts {
        edit_line: Some(12),
        ..Default::default()
    })
    .dhash();
    let ed_panel = render_editor(EditorOpts {
        right_panel_open: true,
        ..Default::default()
    })
    .dhash();
    let ck_base = render_checkout(CheckoutOpts::default()).dhash();

    let base_id = home.capture_with_dhash("Editor", "main.rs", "base frame", ed_base)["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let edit_id = home.capture_with_dhash("Editor", "main.rs", "edit frame", ed_edit)["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let panel_id = home.capture_with_dhash("Editor", "main.rs", "panel frame", ed_panel)["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let checkout_id =
        home.capture_with_dhash("Browser", "Checkout", "checkout form", ck_base)["id"]
            .as_str()
            .unwrap()
            .to_owned();
    let note_id = home
        .run(
            &["ingest", "--feeder", "note", "--text", "text-only note"],
            "",
        )
        .first_json()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut cmd = home.0.command();
    cmd.arg("--home")
        .arg(home.home_dir())
        .arg("rpc")
        .env_clear()
        .env("HOME", home.0.root())
        .env("PATH", "/usr/bin:/bin")
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut call = |req: Value| -> Value {
        writeln!(stdin, "{}", serde_json::to_string(&req).unwrap()).unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        assert!(stdout.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    };

    let matched = call(json!({
        "id": 1,
        "cmd": "similar",
        "item_id": base_id,
        "limit": 6,
        "max_distance": 0.22
    }));
    assert_eq!(matched["ok"], true, "{matched}");
    let arr = matched["result"].as_array().unwrap();
    assert_eq!(arr.len(), 2, "{arr:#?}");
    assert_eq!(arr[0]["id"], edit_id);
    assert_eq!(arr[0]["image"], true);
    assert_eq!(arr[0]["changed_tiles"], 1);
    assert_eq!(arr[1]["id"], panel_id);
    assert_eq!(arr[1]["changed_tiles"], 4);

    // No match within threshold -> ok: true, empty array [].
    let empty = call(json!({
        "id": 2,
        "cmd": "similar",
        "item_id": checkout_id
    }));
    assert_eq!(empty["ok"], true, "{empty}");
    assert_eq!(empty["result"].as_array().unwrap().len(), 0);

    // External CLI write with `--wait 0` must succeed while RPC is idle (zero writer lock held!).
    let ext = home.run(
        &[
            "ingest",
            "--wait",
            "0",
            "--feeder",
            "note",
            "--text",
            "external write while rpc is idle",
        ],
        "",
    );
    assert_eq!(ext.code, 0, "rpc held writer lock while idle: {ext:?}");

    // `image_not_found` and `not_found` return clean errors without killing the session.
    let err_no_hash = call(json!({"id": 3, "cmd": "similar", "item_id": note_id}));
    assert_eq!(err_no_hash["ok"], false);
    assert_eq!(err_no_hash["code"], "image_not_found");

    let err_missing = call(json!({
        "id": 4,
        "cmd": "similar",
        "item_id": "00000000-0000-4000-8000-000000000099"
    }));
    assert_eq!(err_missing["ok"], false);
    assert_eq!(err_missing["code"], "not_found");

    // Subsequent valid query still succeeds cleanly.
    let again = call(json!({
        "id": 5,
        "cmd": "similar",
        "item_id": base_id,
        "limit": 1,
        "since": "1d"
    }));
    assert_eq!(again["ok"], true, "{again}");
    assert_eq!(again["result"].as_array().unwrap().len(), 1);
    assert_eq!(again["result"][0]["id"], edit_id);

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "rpc exited with {status:?}");
}

/// Visual similarity survives both rolling image-ring eviction AND 7-day image payload expiry
/// (spanning the full 30-day text retention window), while accurately reporting `image: None`
/// once pixels are gone and expiring cleanly after 30 days.
#[test]
fn similarity_survives_image_ring_eviction_and_7day_image_expiry() {
    let home = SimilarHome::new("eviction");
    let paths = Paths::under(&home.home_dir()).unwrap();
    let clock = Rc::new(ManualClock::new(unix_ns("2026-10-01T10:00:00Z")));
    Engine::init(&paths, clock.clone(), Duration::from_secs(5)).unwrap();
    let mut engine = Engine::open(&paths, clock.clone(), Duration::from_secs(5)).unwrap();
    engine.set_window_images(true).unwrap();

    let ed_base = render_editor(EditorOpts::default()).dhash();
    let ed_edit = render_editor(EditorOpts {
        edit_line: Some(12),
        ..Default::default()
    })
    .dhash();
    let ed_panel = render_editor(EditorOpts {
        right_panel_open: true,
        ..Default::default()
    })
    .dhash();
    let ck_base = render_checkout(CheckoutOpts::default()).dhash();

    let AppshotStore::Paired(base_id) = engine
        .store_appshot(
            &synthetic_prepared_appshot("Editor", "main.rs base", ed_base, 1),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired appshot");
    };
    clock.advance(60_000_000_000);
    let AppshotStore::Paired(edit_id) = engine
        .store_appshot(
            &synthetic_prepared_appshot("Editor", "main.rs edit", ed_edit, 2),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired appshot");
    };
    clock.advance(60_000_000_000);
    let AppshotStore::Paired(panel_id) = engine
        .store_appshot(
            &synthetic_prepared_appshot("Editor", "main.rs panel", ed_panel, 3),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired appshot");
    };
    clock.advance(60_000_000_000);
    let AppshotStore::Paired(_checkout_id) = engine
        .store_appshot(
            &synthetic_prepared_appshot("Browser", "checkout page", ck_base, 4),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired appshot");
    };

    // Part 1: Force ring eviction of all unpinned images (cap = 1 byte).
    let evicted = engine.evict_image_ring(1).unwrap();
    assert!(
        evicted.len() >= 3,
        "expected unpinned images to evict, got {evicted:?}"
    );
    drop(engine);

    let reader = Reader::open(&paths, clock.clone(), Duration::from_secs(5)).unwrap();
    // Image payload is gone, yet similarity still finds both matches with `image: None`!
    assert_eq!(
        reader.show_image(&base_id).err().map(|e| e.code),
        Some("image_not_found")
    );
    let after_ring = reader.similar(&base_id, &SimilarQuery::default()).unwrap();
    assert_eq!(after_ring.len(), 2);
    assert_eq!(after_ring[0].hit.id, edit_id);
    assert_eq!(after_ring[0].hit.image, None);
    assert_eq!(after_ring[1].hit.id, panel_id);
    assert_eq!(after_ring[1].hit.image, None);
    drop(reader);

    // Part 2: Re-store fresh paired frames and advance clock to Day 15 (past 7-day image expiry,
    // inside 30-day text retention).
    let mut engine = Engine::open(&paths, clock.clone(), Duration::from_secs(5)).unwrap();
    let AppshotStore::Paired(day0_a) = engine
        .store_appshot(
            &synthetic_prepared_appshot("Editor", "day0 frame a", ed_base, 10),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired appshot");
    };
    clock.advance(60_000_000_000);
    let AppshotStore::Paired(day0_b) = engine
        .store_appshot(
            &synthetic_prepared_appshot("Editor", "day0 frame b", ed_edit, 11),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired appshot");
    };
    drop(engine);

    // Advance 15 days -> 7-day image payloads expire, 30-day text + appshot_meta.tiled_dhash live!
    clock.advance(15 * 86_400 * 1_000_000_000);
    let reader15 = Reader::open(&paths, clock.clone(), Duration::from_secs(5)).unwrap();
    assert_eq!(
        reader15.show_image(&day0_a).err().map(|e| e.code),
        Some("image_not_found")
    );
    let after_15d = reader15.similar(&day0_a, &SimilarQuery::default()).unwrap();
    assert!(
        after_15d
            .iter()
            .any(|h| h.hit.id == day0_b && h.hit.image.is_none()),
        "expected day0_b to survive 7-day image expiry via tiled_dhash"
    );
    drop(reader15);

    // Advance past 30 days -> full observation + appshot_meta expire cleanly.
    clock.advance(16 * 86_400 * 1_000_000_000);
    let reader31 = Reader::open(&paths, clock, Duration::from_secs(5)).unwrap();
    assert_eq!(
        reader31
            .similar(&day0_a, &SimilarQuery::default())
            .err()
            .map(|e| e.code),
        Some("not_found")
    );
}

/// `context` collapses visually near-duplicate window/appshot frames even when OCR/AX text
/// differs completely, while preserving visually distinct frames.
#[test]
fn context_collapses_visual_near_duplicates_while_preserving_distinct_frames() {
    let home = SimilarHome::new("context");
    let paths = Paths::under(&home.home_dir()).unwrap();
    let clock = Rc::new(ManualClock::new(unix_ns("2026-10-08T12:00:00Z")));
    Engine::init(&paths, clock.clone(), Duration::from_secs(5)).unwrap();
    let mut engine = Engine::open(&paths, clock.clone(), Duration::from_secs(5)).unwrap();
    engine.set_window_images(true).unwrap();

    let ed_base = render_editor(EditorOpts::default()).dhash();
    let ed_caret = render_editor(EditorOpts {
        caret_on: true,
        edit_line: Some(12),
        ..Default::default()
    })
    .dhash();
    let ck_base = render_checkout(CheckoutOpts::default()).dhash();

    // Disjoint texts ensure text Jaccard is ~0 so ONLY tiled_dhash drives near-dup collapse.
    let AppshotStore::Paired(id_distinct) = engine
        .store_appshot(
            &synthetic_prepared_appshot(
                "Browser",
                "Checkout billing shipping summary totals",
                ck_base,
                1,
            ),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired");
    };
    clock.advance(60_000_000_000);
    let AppshotStore::Paired(id_older_dup) = engine
        .store_appshot(
            &synthetic_prepared_appshot(
                "Editor",
                "Alpha syntax parser tokenizer module",
                ed_base,
                2,
            ),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired");
    };
    clock.advance(60_000_000_000);
    let AppshotStore::Paired(id_newer_dup) = engine
        .store_appshot(
            &synthetic_prepared_appshot(
                "Editor",
                "Omega completely disjoint ocr sentence",
                ed_caret,
                3,
            ),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired");
    };
    drop(engine);

    let reader = Reader::open(&paths, clock, Duration::from_secs(5)).unwrap();
    let brief = reader
        .context(
            "",
            &Brief {
                budget: 800,
                since: Some("1d".into()),
                feeders: vec![Feeder::Window],
                max_images: 0,
                images_only: false,
            },
        )
        .unwrap();

    let bullets: Vec<&str> = brief
        .lines()
        .filter(|l| l.starts_with("- [window "))
        .collect();
    assert_eq!(
        bullets.len(),
        2,
        "expected 1 representative editor frame + 1 distinct browser frame:\n{brief}"
    );
    let has_distinct = brief.contains(&id_distinct[..7]);
    let has_newer = brief.contains(&id_newer_dup[..7]);
    let has_older = brief.contains(&id_older_dup[..7]);
    assert!(has_distinct, "distinct frame must survive:\n{brief}");
    assert!(
        has_newer ^ has_older,
        "exactly one of the two visual near-duplicates must survive:\n{brief}"
    );
}

/// `capture --image --json` emits `near_duplicate_of` on near-duplicate captures without
/// dropping them (omitting the field on non-duplicates), and `rpc moments` with
/// `include_items: true` tags `near_duplicate_of` on hydrated items within the same moment.
#[test]
fn capture_emits_near_duplicate_of_without_dropping_and_rpc_moments_tags_items() {
    let home = SimilarHome::new("capture-moments");
    home.init_with_sources();

    let ed_base = render_editor(EditorOpts::default()).dhash();
    let ed_edit = render_editor(EditorOpts {
        caret_on: true,
        edit_line: Some(12),
        ..Default::default()
    })
    .dhash();
    let ck_base = render_checkout(CheckoutOpts::default()).dhash();

    // 1. First editor capture: no prior near-duplicate -> field omitted.
    let cap1 = home.capture_with_dhash("Editor", "main.rs", "editor base capture", ed_base);
    assert_eq!(cap1["status"], "ok");
    assert_eq!(cap1["image"], true);
    assert!(
        cap1.get("near_duplicate_of").is_none(),
        "first capture must omit near_duplicate_of: {cap1}"
    );
    let id1 = cap1["id"].as_str().unwrap().to_owned();

    // 2. Near-duplicate editor capture: stored (NEVER dropped!) and reports near_duplicate_of = id1.
    let cap2 = home.capture_with_dhash("Editor", "main.rs", "editor caret + edit", ed_edit);
    assert_eq!(cap2["status"], "ok");
    assert_eq!(cap2["image"], true);
    assert_eq!(cap2["near_duplicate_of"], id1, "{cap2}");
    let id2 = cap2["id"].as_str().unwrap().to_owned();
    assert_ne!(id1, id2);

    // 3. Visually distinct capture: stored and omits near_duplicate_of.
    let cap3 = home.capture_with_dhash("Browser", "Checkout", "distinct checkout", ck_base);
    assert_eq!(cap3["status"], "ok");
    assert_eq!(cap3["image"], true);
    assert!(
        cap3.get("near_duplicate_of").is_none(),
        "distinct capture must omit near_duplicate_of: {cap3}"
    );
    let id3 = cap3["id"].as_str().unwrap().to_owned();

    // Verify all 3 captures are actually persisted (never dropped).
    for id in [&id1, &id2, &id3] {
        let shown = home.run(&["show", "--id", id, "--json"], "");
        assert_eq!(shown.code, 0, "capture {id} should be stored: {shown:?}");
    }

    // Verify `rpc moments` with `include_items: true` tags `near_duplicate_of` on id2 -> id1 only.
    let mut cmd = home.0.command();
    cmd.arg("--home")
        .arg(home.home_dir())
        .arg("rpc")
        .env_clear()
        .env("HOME", home.0.root())
        .env("PATH", "/usr/bin:/bin")
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    writeln!(
        stdin,
        "{}",
        json!({"id": 1, "cmd": "moments", "include_items": true})
    )
    .unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    assert!(stdout.read_line(&mut line).unwrap() > 0);
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    let moments = reply["result"]["moments"].as_array().unwrap();
    assert_eq!(
        moments.len(),
        1,
        "all 3 captures should form 1 moment: {moments:#?}"
    );
    let items = reply["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{items:#?}");

    let item_for = |target: &str| {
        items
            .iter()
            .find(|i| i["id"].as_str() == Some(target))
            .expect("item present")
    };
    assert!(
        item_for(&id1).get("near_duplicate_of").is_none(),
        "{}",
        item_for(&id1)
    );
    assert_eq!(
        item_for(&id2)["near_duplicate_of"].as_str(),
        Some(id1.as_str()),
        "{}",
        item_for(&id2)
    );
    assert!(
        item_for(&id3).get("near_duplicate_of").is_none(),
        "{}",
        item_for(&id3)
    );

    drop(stdin);
    assert!(child.wait().unwrap().success());
}
