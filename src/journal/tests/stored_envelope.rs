//! Format 6 (`compact`, denormalized columns, `image/webp` + `dhash`, `WITHOUT ROWID` `vec_i8`,
//! `sessions`/`session_links`, and freelist reclamation after 5 -> 6 migration).
use super::*;
use compact::Columns;

const NOW: &str = "2026-09-11T08:15:00.000000000Z";
const EXPIRY: &str = "2099-01-01T00:00:00.000000000Z";

fn example(name: &str) -> Value {
    serde_json::from_str(match name {
        "text" => include_str!("../../../tests/fixtures/journal/observation-text.json"),
        "paired" => include_str!("../../../tests/fixtures/journal/observation-paired.json"),
        _ => include_str!("../../../tests/fixtures/journal/observation-image.json"),
    })
    .unwrap()
}

/// The columns a writer derives from `envelope`, with wall times canonical as it stores them.
fn columns(envelope: &Value) -> (Vec<String>, [i64; 6]) {
    let s = |v: &Value| v.as_str().unwrap().to_owned();
    let n = |v: &Value| s(v).parse::<i64>().unwrap();
    let (auth, time) = (&envelope["authorization"], &envelope["time"]);
    let texts = vec![
        s(&envelope["observation_id"]),
        s(&envelope["workspace_id"]),
        s(&envelope["source"]["source_id"]),
        s(&envelope["device_id"]),
        s(&envelope["boot_id"]),
        s(&envelope["adapter"]["submission_id"]),
        canonical(&s(&time["wall_start"])).unwrap(),
        canonical(&s(&time["wall_end"])).unwrap(),
        s(&time["clock_domain_id"]),
    ];
    let numbers = [
        n(&envelope["device_sequence"]),
        n(&auth["policy_epoch"]),
        n(&auth["source_epoch"]),
        n(&auth["session_epoch"]),
        n(&time["monotonic_start_ns"]),
        n(&time["monotonic_end_ns"]),
    ];
    (texts, numbers)
}

fn view<'a>((t, n): &'a (Vec<String>, [i64; 6])) -> Columns<'a> {
    Columns {
        observation_id: &t[0],
        workspace_id: &t[1],
        source_id: &t[2],
        device_id: &t[3],
        device_sequence: n[0],
        boot_id: &t[4],
        adapter_submission_id: &t[5],
        policy_epoch: n[1],
        source_epoch: n[2],
        session_epoch: n[3],
        wall_start_utc: &t[6],
        wall_end_utc: &t[7],
        monotonic_start_ns: n[4],
        monotonic_end_ns: n[5],
        clock_domain_id: &t[8],
    }
}

/// Every row of `table` as a read rebuilds it: (rowid, whole envelope), by rowid.
fn rebuilt(db: &Connection, table: &str) -> Vec<(i64, Value)> {
    let sql = format!(
        "SELECT o.rowid,{} FROM {table} o ORDER BY o.rowid",
        compact::stored!()
    );
    let rows = db.query(&sql, &[]).unwrap();
    rows.iter()
        .map(|row| {
            let env = compact::parse_envelope(&row[1..]).unwrap();
            let id = compact::row_observation_id(&row[1..]).unwrap();
            assert_eq!(env.0["observation_id"].as_str(), Some(id.as_str()));
            (integer(row[0].clone()).unwrap(), env.0.clone())
        })
        .collect()
}

/// Each observation id with its whole envelope, keys sorted.
pub(super) fn whole(db: &Connection) -> Vec<(String, String)> {
    let mut rows: Vec<_> = rebuilt(db, "observations")
        .into_iter()
        .map(|(_, e)| {
            (
                e["observation_id"].as_str().unwrap().to_owned(),
                e.to_string(),
            )
        })
        .collect();
    rows.sort();
    rows
}

/// Stores `envelope` the way the writer does and reads it back the way a read does.
fn round_trip(db: &Connection, envelope: &Value, row: &(Vec<String>, [i64; 6])) -> (Value, Value) {
    db.execute("DELETE FROM temp.o", &[]).unwrap();
    let mut stored = envelope.clone();
    compact::compact(&mut stored, &view(row));
    compact::insert(db, "temp.o", None, &view(row), &stored.to_string(), EXPIRY).unwrap();
    let mut read = rebuilt(db, "temp.o");
    (stored, read.remove(0).1)
}

const V5_DDL: &str = "
CREATE TABLE payloads_v5 (
  payload_id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
  modality TEXT NOT NULL CHECK(modality IN ('text','image')),
  projection_version TEXT NOT NULL,
  encoding TEXT NOT NULL CHECK(encoding IN ('approved-text-json','image/png')),
  digest_scheme_version INTEGER NOT NULL CHECK(digest_scheme_version>=1),
  keyed_digest BLOB NOT NULL CHECK(length(keyed_digest)=32),
  data BLOB NOT NULL,
  encoded_bytes INTEGER NOT NULL CHECK(encoded_bytes=length(data)),
  created_at_utc TEXT NOT NULL,
  CHECK((modality='text' AND encoding='approved-text-json' AND encoded_bytes BETWEEN 1 AND 524288)
     OR (modality='image' AND encoding='image/png' AND encoded_bytes BETWEEN 1 AND 4194304)),
  UNIQUE(workspace_id, modality, projection_version, encoding, digest_scheme_version, keyed_digest),
  UNIQUE(payload_id, workspace_id, modality)
) STRICT;
INSERT INTO payloads_v5(rowid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc)
  SELECT rowid,payload_id,workspace_id,modality,projection_version,encoding,digest_scheme_version,keyed_digest,data,encoded_bytes,created_at_utc FROM payloads;

CREATE TABLE coverage_gaps_v5 (
  gap_id TEXT PRIMARY KEY,
  device_id TEXT NOT NULL,
  wall_start_utc TEXT NOT NULL,
  wall_end_utc TEXT NOT NULL,
  reason TEXT NOT NULL CHECK(reason IN (
    'policy_excluded','paused','session_unverified','source_changed',
    'permission_missing','adapter_unavailable','timeout','queue_full',
    'storage_blocked','size_limit','sampling_gap')),
  modality TEXT NOT NULL CHECK(modality IN ('text','image','all')),
  feeder TEXT CHECK(feeder IN ('git','note'))
) STRICT;
INSERT INTO coverage_gaps_v5(rowid,gap_id,device_id,wall_start_utc,wall_end_utc,reason,modality,feeder)
  SELECT rowid,gap_id,device_id,wall_start_utc,wall_end_utc,reason,modality,feeder FROM coverage_gaps;

CREATE TABLE observations_v5 (
  observation_id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
  source_id TEXT NOT NULL,
  device_id TEXT NOT NULL,
  device_sequence INTEGER NOT NULL CHECK(device_sequence>0),
  boot_id TEXT NOT NULL,
  adapter_submission_id TEXT NOT NULL,
  policy_epoch INTEGER NOT NULL CHECK(policy_epoch>=0),
  source_epoch INTEGER NOT NULL CHECK(source_epoch>=0),
  session_epoch INTEGER NOT NULL CHECK(session_epoch>=0),
  wall_start_utc TEXT NOT NULL,
  wall_end_utc TEXT NOT NULL,
  monotonic_start_ns INTEGER NOT NULL CHECK(monotonic_start_ns>=0),
  monotonic_end_ns INTEGER NOT NULL CHECK(monotonic_end_ns>=monotonic_start_ns),
  clock_domain_id TEXT NOT NULL,
  envelope_json TEXT NOT NULL CHECK(json_valid(envelope_json)),
  locator TEXT,
  FOREIGN KEY(source_id,workspace_id) REFERENCES sources(source_id,workspace_id),
  UNIQUE(observation_id,workspace_id),
  UNIQUE(device_id,device_sequence),
  UNIQUE(workspace_id,source_id,adapter_submission_id),
  CHECK(json_type(envelope_json,'$.observation_id') IS 'text' AND json_extract(envelope_json,'$.observation_id') IS observation_id),
  CHECK(json_type(envelope_json,'$.workspace_id') IS 'text' AND json_extract(envelope_json,'$.workspace_id') IS workspace_id),
  CHECK(json_type(envelope_json,'$.source.source_id') IS 'text' AND json_extract(envelope_json,'$.source.source_id') IS source_id),
  CHECK(json_type(envelope_json,'$.device_id') IS 'text' AND json_extract(envelope_json,'$.device_id') IS device_id),
  CHECK(json_type(envelope_json,'$.boot_id') IS 'text' AND json_extract(envelope_json,'$.boot_id') IS boot_id),
  CHECK(json_type(envelope_json,'$.adapter.submission_id') IS 'text' AND json_extract(envelope_json,'$.adapter.submission_id') IS adapter_submission_id),
  CHECK(json_type(envelope_json,'$.time.clock_domain_id') IS 'text' AND json_extract(envelope_json,'$.time.clock_domain_id') IS clock_domain_id),
  CHECK(json_type(envelope_json,'$.authorization.class') IS 'text' AND json_extract(envelope_json,'$.authorization.class') IS 'capture'),
  CHECK(json_type(envelope_json,'$.device_sequence') IS 'text' AND json_extract(envelope_json,'$.device_sequence') IS CAST(device_sequence AS TEXT)),
  CHECK(json_type(envelope_json,'$.authorization.policy_epoch') IS 'text' AND json_extract(envelope_json,'$.authorization.policy_epoch') IS CAST(policy_epoch AS TEXT)),
  CHECK(json_type(envelope_json,'$.authorization.source_epoch') IS 'text' AND json_extract(envelope_json,'$.authorization.source_epoch') IS CAST(source_epoch AS TEXT)),
  CHECK(json_type(envelope_json,'$.authorization.session_epoch') IS 'text' AND json_extract(envelope_json,'$.authorization.session_epoch') IS CAST(session_epoch AS TEXT))
) STRICT;

CREATE TABLE embedding_v5 (
  payload_id TEXT PRIMARY KEY REFERENCES payloads(payload_id),
  model_id TEXT NOT NULL,
  dim INTEGER NOT NULL CHECK(dim=256),
  dtype TEXT NOT NULL CHECK(dtype='f32'),
  vec BLOB NOT NULL CHECK(length(vec)=1024),
  created_at TEXT NOT NULL
) STRICT;
";

const V5_SWAP: &str = "
DROP TABLE IF EXISTS session_frames;
DROP TABLE IF EXISTS appshot_meta;
DROP TABLE IF EXISTS session_links;
DROP TABLE IF EXISTS sessions;
DROP TABLE embedding;
DROP TABLE observations;
DROP TABLE payloads;
DROP TABLE coverage_gaps;
ALTER TABLE payloads_v5 RENAME TO payloads;
ALTER TABLE observations_v5 RENAME TO observations;
ALTER TABLE coverage_gaps_v5 RENAME TO coverage_gaps;
ALTER TABLE embedding_v5 RENAME TO embedding;
DROP INDEX IF EXISTS payload_refs_by_payload;
CREATE INDEX payload_refs_by_payload ON observation_payloads(payload_id);
CREATE INDEX observations_by_scope_time ON observations(workspace_id,wall_start_utc,device_sequence);
CREATE INDEX observations_by_workspace_sequence ON observations(workspace_id,device_sequence);
CREATE INDEX observations_by_source_time ON observations(source_id,wall_start_utc);
CREATE INDEX observations_by_source_locator ON observations(source_id,workspace_id,locator,wall_start_utc,observation_id);
UPDATE schema_meta SET value='5' WHERE key='schema_version';
";

/// Rewrites a Format 6 store as genuine Format 5: whole envelopes, 17-col `observations`,
/// 10-col `payloads`, 2-feeder `coverage_gaps`, `f32` `embedding`, and no `sessions` tables.
pub(super) fn to_format_5(db: &Connection) {
    let obs_rows = db
        .query(
            concat!(
                "SELECT o.rowid,",
                compact::stored!(),
                " FROM observations o ORDER BY o.rowid"
            ),
            &[],
        )
        .unwrap();
    let emb_rows = db
        .query(
            "SELECT payload_id, model_id, vec_i8, created_at FROM embedding",
            &[],
        )
        .unwrap();

    db.execute("PRAGMA foreign_keys=OFF", &[]).unwrap();
    execute_script(db, V5_DDL).unwrap();
    for row in &obs_rows {
        let columns = Columns::from_row(&row[2..]).unwrap();
        let mut envelope: Value = serde_json::from_str(text(&row[1]).unwrap()).unwrap();
        compact::expand(&mut envelope, &columns);
        let rowid = integer(row[0].clone()).unwrap();
        let encoded = envelope.to_string();
        db.execute(
            "INSERT INTO observations_v5(rowid,observation_id,workspace_id,source_id,device_id,device_sequence,boot_id,adapter_submission_id,policy_epoch,source_epoch,session_epoch,wall_start_utc,wall_end_utc,monotonic_start_ns,monotonic_end_ns,clock_domain_id,envelope_json,locator) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,json_extract(?17,'$.item.locator'))",
            &[
                Param::Integer(rowid),
                Param::Text(columns.observation_id),
                Param::Text(columns.workspace_id),
                Param::Text(columns.source_id),
                Param::Text(columns.device_id),
                Param::Integer(columns.device_sequence),
                Param::Text(columns.boot_id),
                Param::Text(columns.adapter_submission_id),
                Param::Integer(columns.policy_epoch),
                Param::Integer(columns.source_epoch),
                Param::Integer(columns.session_epoch),
                Param::Text(columns.wall_start_utc),
                Param::Text(columns.wall_end_utc),
                Param::Integer(columns.monotonic_start_ns),
                Param::Integer(columns.monotonic_end_ns),
                Param::Text(columns.clock_domain_id),
                Param::Text(&encoded),
            ],
        )
        .unwrap();
    }
    for row in &emb_rows {
        let payload_id = text(&row[0]).unwrap();
        let model_id = text(&row[1]).unwrap();
        let Cell::Blob(bytes) = &row[2] else {
            panic!("vec_i8 blob");
        };
        let created_at = text(&row[3]).unwrap();
        let q = QuantizedVec::from_bytes(bytes).unwrap();
        let deq = q.dequantize();
        let mut f32_bytes = Vec::with_capacity(256 * 4);
        for v in deq {
            f32_bytes.extend_from_slice(&v.to_le_bytes());
        }
        db.execute(
            "INSERT INTO embedding_v5 VALUES(?1,?2,256,'f32',?3,?4)",
            &[
                Param::Text(payload_id),
                Param::Text(model_id),
                Param::Blob(&f32_bytes),
                Param::Text(created_at),
            ],
        )
        .unwrap();
    }
    execute_script(db, V5_SWAP).unwrap();
    assert!(
        db.query("PRAGMA foreign_key_check", &[])
            .unwrap()
            .is_empty()
    );
    db.execute("PRAGMA foreign_keys=ON", &[]).unwrap();
}

/// Minimal valid lossless WebP (1x1 pixel) with no EXIF/XMP/ANIM chunks.
fn valid_lossless_webp() -> Vec<u8> {
    // VP8L signature byte 0x2f + 4-byte 1x1 header + minimal stream bytes (padded to even).
    let chunk = [0x2fu8, 0x00, 0x00, 0x00, 0x00, 0x00];
    let riff_size = (4 + 8 + chunk.len()) as u32;
    let mut out = Vec::with_capacity(8 + riff_size as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8L");
    out.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
    out.extend_from_slice(&chunk);
    out
}

#[test]
fn format_5_upgrades_to_format_6_with_int8_vectors_and_reclaimed_freelist() {
    let f = Fixture::new();
    let mut j = f.create();
    // Write 120 synthetic notes so Format 5 -> 6 envelope compaction frees many pages.
    let first = submitted(&j, &format!("{CANARY}0"), "personal", NOW, true);
    register(&mut j, &first);
    commit(&mut j, first);
    for i in 1..120 {
        let s = submitted(&j, &format!("{CANARY}{i}"), "personal", NOW, false);
        if i == 1 {
            register(&mut j, &s);
        }
        commit(&mut j, s);
    }
    // Keep rows well past test wall clock so upgrade_store does not expire them.
    for table in ["observation_expiry", "observation_payloads", "observations"] {
        j.db.execute(
            &format!("UPDATE {table} SET expires_at_utc='{EXPIRY}'"),
            &[],
        )
        .unwrap();
    }
    // Backfill embeddings via FakeEncoder, then downgrade to genuine Format 5 (f32 1024B).
    drop(j);
    assert_eq!(
        backfill(&f.directory, f.key.as_ref(), &FakeEncoder).unwrap(),
        120
    );
    let j = f.reopen();
    to_format_5(&j.db);
    assert!(checkpoint(&j.db).unwrap());
    let _ = j.db.execute("PRAGMA incremental_vacuum", &[]);
    assert!(checkpoint(&j.db).unwrap());

    let before_rows = whole(&j.db);
    let bytes_sql = "SELECT sum(length(envelope_json)) FROM observations";
    let before_env = integer(j.db.scalar(bytes_sql, &[]).unwrap()).unwrap();
    let emb_before: Vec<(String, Vec<f32>)> =
        j.db.query(
            "SELECT payload_id, vec FROM embedding ORDER BY payload_id",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|row| {
            let pid = text(&row[0]).unwrap().to_owned();
            let Cell::Blob(b) = &row[1] else {
                panic!("f32 blob");
            };
            assert_eq!(b.len(), 1024);
            let v: Vec<f32> = b
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            (pid, v)
        })
        .collect();
    assert_eq!(emb_before.len(), 120);
    drop(j);

    let size_v5 = fs::metadata(f.directory.join("journal.db")).unwrap().len();
    let other = Fixture::new();
    let fresh = other.create();

    // Reopen triggers Format 5 -> 6 migration + PRAGMA incremental_vacuum + checkpoint.
    let j = f.reopen();
    assert_eq!(
        j.db.scalar(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[]
        )
        .unwrap(),
        Cell::Text("6".into())
    );
    assert_eq!(whole(&j.db), before_rows);
    let after_env = integer(j.db.scalar(bytes_sql, &[]).unwrap()).unwrap();
    assert!(
        after_env * 4 < before_env * 3,
        "envelopes must shrink: {before_env} -> {after_env}"
    );
    // Neon audit bug (b): freelist must be 0 and file size must actually shrink!
    assert_eq!(
        j.db.scalar("PRAGMA freelist_count", &[]).unwrap(),
        Cell::Integer(0),
        "Format 5 -> 6 must reclaim freed pages"
    );
    let size_v6 = fs::metadata(f.directory.join("journal.db")).unwrap().len();
    eprintln!(
        "H3+H4 120-row Format 5 -> 6: db_bytes {} -> {} ({:.1}%), env_bytes {} -> {} ({:.1}%), freelist=0",
        size_v5,
        size_v6,
        (size_v6 as f64 - size_v5 as f64) * 100.0 / size_v5 as f64,
        before_env,
        after_env,
        (after_env as f64 - before_env as f64) * 100.0 / before_env as f64
    );
    assert!(
        size_v6 < size_v5,
        "migrated Format 6 db ({size_v6} B) must be smaller than Format 5 ({size_v5} B)"
    );

    // Verify all 120 embeddings migrated cleanly to 260 B WITHOUT ROWID vec_i8 with cosine err < 0.001.
    let emb_after =
        j.db.query(
            "SELECT payload_id, vec_i8 FROM embedding ORDER BY payload_id",
            &[],
        )
        .unwrap();
    assert_eq!(emb_after.len(), emb_before.len());
    for ((pid_b, vec_b), row_a) in emb_before.iter().zip(emb_after.iter()) {
        assert_eq!(text(&row_a[0]).unwrap(), pid_b);
        let Cell::Blob(bytes) = &row_a[1] else {
            panic!("vec_i8 blob");
        };
        assert_eq!(bytes.len(), 260);
        let q = QuantizedVec::from_bytes(bytes).unwrap();
        let deq = q.dequantize();
        let dot: f32 = vec_b.iter().zip(deq.iter()).map(|(a, b)| a * b).sum();
        let nb: f32 = vec_b.iter().map(|a| a * a).sum::<f32>().sqrt();
        let na: f32 = deq.iter().map(|a| a * a).sum::<f32>().sqrt();
        let cos = dot / (nb * na);
        assert!((1.0 - cos).abs() < 0.001, "cosine drift for {pid_b}: {cos}");
    }

    // Schema catalog of migrated Format 6 matches a fresh Format 6 store (modulo ALTER RENAME quotes).
    let normalize_catalog = |db: &Connection| -> Vec<(String, String, String)> {
        db.query(
            "SELECT type,name,ifnull(sql,'') FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY 1,2",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|row| {
            let sql = text(&row[2])
                .unwrap()
                .replace("CREATE TABLE \"", "CREATE TABLE ")
                .replace("\" (", " (");
            (
                text(&row[0]).unwrap().to_owned(),
                text(&row[1]).unwrap().to_owned(),
                sql,
            )
        })
        .collect()
    };
    assert_eq!(normalize_catalog(&j.db), normalize_catalog(&fresh.db));
    assert_eq!(
        j.search(&workspace(), &format!("{CANARY}119"), 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn every_envelope_reads_back_exactly_as_written() {
    let f = Fixture::new();
    let j = f.create();
    j.db.execute(
        "CREATE TEMP TABLE o AS SELECT * FROM observations WHERE 0",
        &[],
    )
    .unwrap();
    let canonical_times = |mut v: Value| {
        v["time"]["wall_start"] = json!(NOW);
        v["time"]["wall_end"] = json!(NOW);
        let time = v["time"].clone();
        for rep in v["representations"].as_array_mut().unwrap() {
            rep["time"] = time.clone();
        }
        v
    };
    let mut skewed = canonical_times(example("text"));
    skewed["device_sequence"] = json!("0042");
    let cases = [
        ("text", example("text")),
        ("paired", example("paired")),
        ("image", example("image")),
        ("text, canonical times", canonical_times(example("text"))),
        ("paired, equal times", canonical_times(example("paired"))),
        ("text, a field unlike its column", skewed),
    ];
    for (name, envelope) in cases {
        let row = columns(&envelope);
        let (stored, read) = round_trip(&j.db, &envelope, &row);
        assert_eq!(read, envelope, "{name}");
        assert!(stored.get("observation_id").is_none(), "{name}");
        assert!(stored["authorization"].get("class").is_none(), "{name}");
        let reps = |v: &Value| v["representations"].as_array().unwrap().len();
        assert_eq!(reps(&read), reps(&envelope), "{name}");
    }
    let row = columns(&canonical_times(example("text")));
    let (stored, _) = round_trip(&j.db, &canonical_times(example("text")), &row);
    assert!(stored.get("time").is_none());
    assert!(stored["representations"][0].get("time").is_none());
    let paired = canonical_times(example("paired"));
    let (stored, _) = round_trip(&j.db, &paired, &columns(&paired));
    assert!(stored.get("time").is_none());
    assert!(stored["representations"][1].get("time").is_some());
    let (stored, _) = round_trip(&j.db, &example("text"), &columns(&example("text")));
    assert!(
        stored.get("time").is_some(),
        "milliseconds are not the stored form"
    );
    // Also verify single-column legacy row compatibility in parse_envelope & row_observation_id.
    let whole_str = example("text").to_string();
    let legacy_row = vec![Cell::Text(whole_str)];
    assert_eq!(
        compact::row_observation_id(&legacy_row).unwrap(),
        example("text")["observation_id"].as_str().unwrap()
    );
    assert_eq!(
        compact::parse_envelope(&legacy_row).unwrap().0["authorization"]["class"],
        "capture"
    );
}

#[test]
fn the_writer_stores_the_compact_form_and_reads_return_the_whole_envelope() {
    let f = Fixture::new();
    let mut j = f.create();
    for paired in [false, true] {
        let s = submitted(&j, CANARY, "personal", NOW, paired);
        register(&mut j, &s);
        let (id, _) = commit(&mut j, s);
        let raw =
            j.db.scalar(
                "SELECT envelope_json FROM observations WHERE observation_id=?1",
                &[Param::Text(&id)],
            )
            .unwrap();
        let raw: Value = serde_json::from_str(text(&raw).unwrap()).unwrap();
        let record = j.item(&workspace(), &id).unwrap().unwrap();
        assert!(raw.get("observation_id").is_none());
        assert!(raw.get("time").is_none());
        assert_eq!(record.envelope["observation_id"], id.as_str());
        assert_eq!(record.envelope["authorization"]["class"], "capture");
        assert_eq!(schema::validate_envelope(&record.envelope), Ok(()));
        let mut again = record.envelope.clone();
        compact::compact(&mut again, &view(&columns(&record.envelope)));
        assert_eq!(again, raw, "paired={paired}");
    }
}

#[test]
fn format_6_supports_webp_dhash_and_sessions_cascade() {
    let f = Fixture::new();
    let mut j = f.create();
    let mut s = submitted(&j, CANARY, "personal", NOW, true);
    register(&mut j, &s);
    // Replace image payload with image/webp + 128-byte tiled dHash using a matching keyed digest.
    let webp = valid_lossless_webp();
    let webp_len = webp.len();
    let proj = s
        .payloads
        .iter()
        .find(|p| p.modality == Modality::Image)
        .unwrap()
        .projection_version
        .clone();
    let mut webp_payload =
        j.prepare_payload(&s.workspace, Modality::Image, "image/webp", &proj, webp);
    webp_payload.dhash = Some(vec![0x5Au8; 128]);
    let img_idx = s
        .payloads
        .iter()
        .position(|p| p.modality == Modality::Image)
        .unwrap();
    s.payloads[img_idx] = webp_payload;
    let reps = s.metadata["representations"].as_array_mut().unwrap();
    let img_rep = reps.iter_mut().find(|r| r["kind"] == "image").unwrap();
    img_rep["mime_type"] = json!("image/webp");
    img_rep["encoded_bytes"] = json!(webp_len);
    img_rep["stored_width"] = json!(1);
    img_rep["stored_height"] = json!(1);
    img_rep["crop_in_source_pixels"] = json!({"x": 0, "y": 0, "width": 1, "height": 1});
    img_rep["opaque_masks_in_stored_pixels"] = json!([]);
    let (obs_id, _) = commit(&mut j, s);

    // Verify stored WebP encoding and 128 B dhash.
    let rows =
        j.db.query(
            "SELECT encoding, length(dhash) FROM payloads WHERE modality='image'",
            &[],
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][0], Cell::Text("image/webp".into()));
    assert_eq!(rows[0][1], Cell::Integer(128));

    // Verify invalid dhash length (e.g. 16 bytes) drops the bad image modality at intake.
    let mut bad = submitted(&j, CANARY, "personal", NOW, true);
    bad.payloads
        .iter_mut()
        .find(|p| p.modality == Modality::Image)
        .unwrap()
        .dhash = Some(vec![0u8; 16]);
    let (bad_id, _) = commit(&mut j, bad);
    let bad_rec = j.item(&workspace(), &bad_id).unwrap().unwrap();
    assert_eq!(bad_rec.envelope["modality_status"]["image"], "failed");
    assert_eq!(
        j.db.scalar("SELECT count(*) FROM payloads WHERE modality='image'", &[])
            .unwrap(),
        Cell::Integer(1)
    );

    // Verify sessions + session_links + session_frames FK cascade behavior on forget.
    j.db.execute(
        "INSERT INTO sessions VALUES('sess-1','personal','auth-fix','committed','walkthrough',?2,?1,?1,?1)",
        &[Param::Text(NOW), Param::Text(&obs_id)],
    )
    .unwrap();
    j.db.execute(
        "INSERT INTO session_links VALUES('sess-1',?1,NULL,'produced','brief',?2)",
        &[Param::Text(&obs_id), Param::Text(NOW)],
    )
    .unwrap();
    j.db.execute(
        "INSERT INTO session_links VALUES('sess-1',NULL,'repo:fatfish','anchor','repo:fatfish',?1)",
        &[Param::Text(NOW)],
    )
    .unwrap();
    j.db.execute(
        "INSERT INTO session_frames VALUES('frame-1','sess-1',?1,1,1,1,1,'pinned','cap',X'89504e47',?2)",
        &[Param::Text(&obs_id), Param::Text(NOW)],
    )
    .unwrap();
    j.forget(
        &Forget::Item {
            workspace: workspace(),
            observation_id: obs_id,
        },
        || Ok(()),
    )
    .unwrap();
    assert_eq!(
        j.db.scalar(
            "SELECT count(*) FROM sessions WHERE session_id='sess-1'",
            &[]
        )
        .unwrap(),
        Cell::Integer(0),
        "ON DELETE CASCADE on sessions.brief_item_id"
    );
    assert_eq!(
        j.db.scalar(
            "SELECT count(*) FROM session_links WHERE session_id='sess-1'",
            &[]
        )
        .unwrap(),
        Cell::Integer(0),
        "ON DELETE CASCADE on session_links"
    );
    assert_eq!(
        j.db.scalar(
            "SELECT count(*) FROM session_frames WHERE session_id='sess-1'",
            &[]
        )
        .unwrap(),
        Cell::Integer(0),
        "ON DELETE CASCADE on session_frames"
    );
}
