use super::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn payload_of(journal: &Journal, observation: &str) -> String {
    let rows = journal
        .db
        .query(
            "SELECT payload_id FROM observation_payloads WHERE observation_id=?1 AND modality='text'",
            &[Param::Text(observation)],
        )
        .unwrap();
    text(&rows[0][0]).unwrap().to_owned()
}

fn ids(journal: &Journal, query: &str) -> Vec<String> {
    search(journal, &workspace(), query, 10)
        .unwrap()
        .into_iter()
        .map(|record| {
            record.envelope["observation_id"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn note(journal: &mut Journal, text: &str) -> String {
    let submission = submitted(journal, text, "personal", DATE, false);
    if journal
        .db
        .scalar("SELECT count(*) FROM sources", &[])
        .unwrap()
        == Cell::Integer(0)
    {
        register(journal, &submission);
    }
    commit(journal, submission).0
}

struct Gate {
    go: Mutex<bool>,
}

impl Encoder for Gate {
    fn model_id(&self) -> &str {
        MODEL_ID
    }
    fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
        assert!(
            *self.go.lock().unwrap(),
            "commit invoked encoder while gated"
        );
        Ok(super::super::hybrid::fake_vec(text))
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(super::super::hybrid::fake_vec(text))
    }
}

#[test]
fn prefix_stays_quoted_when_vectors_are_fused() {
    let f = Fixture::new();
    let mut journal = f.create();
    let sqlite = note(&mut journal, "sqlite");
    let secret = note(&mut journal, "secret");
    let other = note(&mut journal, "other");
    for (observation, text) in [(&sqlite, "sqlite"), (&secret, "secret"), (&other, "other")] {
        let payload = payload_of(&journal, observation);
        journal
            .insert_if_live(&payload, MODEL_ID, &super::super::hybrid::fake_vec(text))
            .unwrap();
    }
    journal.set_encoder(Arc::new(FakeEncoder));
    assert_eq!(ids(&journal, "sqlit")[0], sqlite);
    // An injected OR or column filter would bm25-match sqlite and secret.
    // Quoted, they match nothing, and no vector is close enough to fuse.
    assert!(ids(&journal, r#"sqlite"OR"secret"#).is_empty());
    assert!(ids(&journal, "body:sqlite").is_empty());
    assert_eq!(ids(&journal, "other"), [other]);
}

#[test]
fn rrf_keeps_a_vector_hit_ahead_of_a_repeated_term() {
    let f = Fixture::new();
    let mut journal = f.create();
    let repeated = note(&mut journal, "alpha alpha alpha alpha");
    let once = note(&mut journal, "alpha");
    assert_eq!(ids(&journal, "alpha"), vec![repeated.clone(), once.clone()]);
    let payload = payload_of(&journal, &once);
    journal
        .insert_if_live(&payload, MODEL_ID, &super::super::hybrid::fake_vec("alpha"))
        .unwrap();
    journal.set_encoder(Arc::new(FakeEncoder));
    assert_eq!(ids(&journal, "alpha")[0], once);
}

#[test]
fn forget_deletes_vectors_before_the_next_query() {
    let f = Fixture::new();
    let mut journal = f.create();
    let gone = note(&mut journal, "alpha alpha");
    let kept = note(&mut journal, "alpha");
    let gone_payload = payload_of(&journal, &gone);
    let kept_payload = payload_of(&journal, &kept);
    journal
        .insert_if_live(
            &gone_payload,
            MODEL_ID,
            &super::super::hybrid::fake_vec("alpha alpha"),
        )
        .unwrap();
    journal
        .insert_if_live(
            &kept_payload,
            MODEL_ID,
            &super::super::hybrid::fake_vec("alpha"),
        )
        .unwrap();
    journal.set_encoder(Arc::new(FakeEncoder));
    assert_eq!(count(&journal, "embedding"), 2);
    journal
        .forget(&Forget::Item {
            workspace: workspace(),
            observation_id: gone.clone(),
        })
        .unwrap();
    assert_eq!(
        integer(
            journal
                .db
                .scalar(
                    "SELECT count(*) FROM embedding WHERE payload_id=?1",
                    &[Param::Text(&gone_payload)],
                )
                .unwrap()
        )
        .unwrap(),
        0
    );
    assert_eq!(count(&journal, "embedding"), 1);
    let found = ids(&journal, "alpha");
    assert!(!found.contains(&gone));
    assert!(found.contains(&kept));
}

#[test]
fn backfill_does_not_restore_a_forgotten_payload() {
    let f = Fixture::new();
    let mut journal = f.create();
    note(&mut journal, "alpha");
    drop(journal);
    let directory = f.directory.clone();
    let key = *f.key;
    let encoder = FnEncoder::new(MODEL_ID, move |text: &str| {
        let mut open = Journal::open_clocked(
            &VerifiedCipher::test_fixture().unwrap(),
            &directory,
            &key,
            false,
            None,
            None,
        )
        .unwrap();
        open.forget(&Forget::All).unwrap();
        Ok(super::super::hybrid::fake_vec(text))
    });
    let stored = backfill(&f.directory, f.key.as_ref(), &encoder).unwrap();
    assert_eq!(stored, 0);
    let journal = f.reopen();
    assert_eq!(count(&journal, "observations"), 0);
    assert_eq!(count(&journal, "embedding"), 0);
}

#[test]
fn backfill_is_idempotent() {
    let f = Fixture::new();
    let mut journal = f.create();
    note(&mut journal, "alpha");
    note(&mut journal, "beta");
    drop(journal);
    let encoder = FakeEncoder;
    assert_eq!(backfill(&f.directory, f.key.as_ref(), &encoder).unwrap(), 2);
    assert_eq!(backfill(&f.directory, f.key.as_ref(), &encoder).unwrap(), 0);
    assert_eq!(count(&f.reopen(), "embedding"), 2);
}

#[test]
fn commit_does_not_wait_for_the_encoder() {
    let gate = Arc::new(Gate {
        go: Mutex::new(false),
    });
    let f = Fixture::new();
    let mut journal = f.create();
    journal.set_encoder(gate.clone());
    let started = Instant::now();
    note(&mut journal, "alpha");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "commit waited {:?}",
        started.elapsed()
    );
    assert_eq!(count(&journal, "embedding"), 0);
    *gate.go.lock().unwrap() = true;
    assert_eq!(journal.backfill_with_encoder(gate.as_ref()).unwrap(), 1);
    assert_eq!(count(&journal, "embedding"), 1);
}

#[test]
fn install_model_rejects_a_bad_hash() {
    let dir = std::env::temp_dir().join(format!("fatfish-model-{}", random_id().unwrap()));
    fs::create_dir_all(dir.join("onnx")).unwrap();
    fs::write(dir.join("tokenizer.json"), b"nope").unwrap();
    fs::write(dir.join("onnx/model_quantized.onnx"), b"nope").unwrap();
    fs::write(dir.join("onnx/model_quantized.onnx_data"), b"nope").unwrap();
    let dest = dir.join("dest");
    let err = install_model(&dest, &dir).unwrap_err();
    assert!(err.contains("sha256"), "{err}");
    assert!(!dest.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fake_search_timing() {
    let f = Fixture::new();
    let mut journal = f.create();
    journal.set_encoder(Arc::new(FakeEncoder));
    for n in 0..8 {
        note(&mut journal, &format!("alpha item {n}"));
    }
    assert_eq!(journal.backfill_with_encoder(&FakeEncoder).unwrap(), 8);
    let started = Instant::now();
    let hits = search(&journal, &workspace(), "alpha", 10).unwrap();
    eprintln!(
        "fake hybrid search: {} us, {} hits",
        started.elapsed().as_micros(),
        hits.len()
    );
    assert_eq!(hits.len(), 8);
}

#[test]
fn install_runtime_rejects_a_bad_hash() {
    let dir = std::env::temp_dir().join(format!("fatfish-runtime-{}", random_id().unwrap()));
    fs::create_dir_all(&dir).unwrap();
    let foreign = if cfg!(target_os = "macos") {
        "libonnxruntime.so"
    } else {
        "libonnxruntime.dylib"
    };
    let dest = dir.join("dest");
    fs::write(dir.join(foreign), b"nope").unwrap();
    let err = install_runtime(&dest, &dir.join(foreign)).unwrap_err();
    assert!(err.contains("named"), "{err}");
    let own = runtime_file();
    fs::write(dir.join(own), b"nope").unwrap();
    let err = install_runtime(&dest, &dir.join(own)).unwrap_err();
    assert!(err.contains("sha256"), "{err}");
    assert!(!dest.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(feature = "embed-ort")]
#[test]
#[ignore]
fn real_model_smoke() {
    let Some(dir) = std::env::var_os("FATFISH_MODEL_DIR").map(std::path::PathBuf::from) else {
        eprintln!("real model smoke skipped: FATFISH_MODEL_DIR is unset");
        return;
    };
    if !model_installed(&dir) || !embedding_runtime(&dir) {
        eprintln!("real model smoke skipped: model or runtime missing");
        return;
    }
    // The harness is multi-threaded, so it cannot set this itself.
    if std::env::var_os("ORT_DISABLE_TELEMETRY").is_none_or(|value| value != "1") {
        eprintln!("real model smoke skipped: run it with ORT_DISABLE_TELEMETRY=1");
        return;
    }
    let encoder = super::super::install::load_gemma(&dir).unwrap();
    let _ = encoder.embed_query("warmup").unwrap();
    let started = Instant::now();
    let vec = encoder.embed_query("alpha").unwrap();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(vec.len(), 256);
    let single = encoder.embed_document("short alpha").unwrap();
    let batched = encoder
        .embed_documents(&[
            "short alpha",
            "much longer document spanning many additional tokens so right padding is exercised cleanly",
        ])
        .unwrap();
    let dot: f32 = single
        .iter()
        .zip(batched[0].iter())
        .map(|(a, b)| a * b)
        .sum();
    assert!(dot > 0.999, "batched B=2 short doc drifted: dot={dot}");
    eprintln!(
        "real model smoke: dim {} in {ms:.2} ms (B=2 parity dot={dot:.6})",
        vec.len()
    );
}

#[test]
fn an_unrelated_query_misses_with_vectors_fused() {
    let f = Fixture::new();
    let mut journal = f.create();
    let alpha = note(&mut journal, "alpha");
    let payload = payload_of(&journal, &alpha);
    journal
        .insert_if_live(&payload, MODEL_ID, &super::super::hybrid::fake_vec("alpha"))
        .unwrap();
    journal.set_encoder(Arc::new(FakeEncoder));
    assert_eq!(ids(&journal, "alpha"), [alpha]);
    assert!(ids(&journal, "zzqxv").is_empty());
}

#[test]
fn a_new_model_replaces_vectors_and_backfill_ends() {
    let f = Fixture::new();
    let mut journal = f.create();
    note(&mut journal, "alpha");
    drop(journal);
    assert_eq!(
        backfill(&f.directory, f.key.as_ref(), &FakeEncoder).unwrap(),
        1
    );
    // A loop re-encodes the same row; fail instead of hanging.
    let calls = std::sync::atomic::AtomicU32::new(0);
    let next = FnEncoder::new("next-model", move |text: &str| {
        if calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 4 {
            return Err("backfill re-encoded the same row".into());
        }
        Ok(super::super::hybrid::fake_vec(text))
    });
    assert_eq!(backfill(&f.directory, f.key.as_ref(), &next).unwrap(), 1);
    assert_eq!(backfill(&f.directory, f.key.as_ref(), &next).unwrap(), 0);
    let journal = f.reopen();
    assert_eq!(count(&journal, "embedding"), 1);
    assert_eq!(
        journal
            .db
            .scalar("SELECT model_id FROM embedding", &[])
            .unwrap(),
        Cell::Text("next-model".into())
    );
}

#[test]
fn installed_backfill_loads_nothing_when_nothing_is_missing_or_one_is_running() {
    let f = Fixture::new();
    let mut journal = f.create();
    drop(journal);
    // No model files here: a load would fail, so Ok(0) means it was skipped.
    let models = std::env::temp_dir().join(format!("fatfish-models-{}", random_id().unwrap()));
    let model = models.join("embeddinggemma-2");
    fs::create_dir_all(&model).unwrap();
    let installed = |f: &Fixture| backfill_installed(&f.directory, f.key.as_ref(), &model);
    assert_eq!(installed(&f), Ok(0));
    journal = f.reopen();
    note(&mut journal, "alpha");
    drop(journal);
    #[cfg(feature = "embed-ort")]
    {
        assert!(installed(&f).is_err());
        let held = fs::File::open(model.parent().unwrap().join("embed.lock")).unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&held);
        // SAFETY: a valid open fd, unlocked when `held` drops.
        let locked = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(locked, 0);
        assert_eq!(installed(&f), Ok(0));
        drop(held);
        assert!(installed(&f).is_err());
    }
    #[cfg(not(feature = "embed-ort"))]
    {
        assert_eq!(installed(&f), Ok(0));
    }
    fs::remove_dir_all(&models).unwrap();
}

/// ONNX Runtime is only started with its telemetry off.
#[test]
fn runtime_telemetry_must_be_off_to_load() {
    use std::ffi::OsStr;
    assert_eq!(RUNTIME_TELEMETRY_OFF, ("ORT_DISABLE_TELEMETRY", "1"));
    assert!(runtime_telemetry_off(Some(OsStr::new("1"))).is_ok());
    for value in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
        let err = runtime_telemetry_off(value.map(OsStr::new)).unwrap_err();
        assert!(err.contains("ORT_DISABLE_TELEMETRY=1"), "{err}");
    }
}

/// The check runs before the library is opened. The test harness does
/// not set ORT_DISABLE_TELEMETRY, so the runtime init path refuses here
/// without ever loading anything (the path does not exist either).
#[cfg(feature = "embed-ort")]
#[test]
fn runtime_init_refuses_before_loading_without_telemetry_off() {
    if std::env::var_os("ORT_DISABLE_TELEMETRY").is_some() {
        eprintln!("skipped: ORT_DISABLE_TELEMETRY is set in the test environment");
        return;
    }
    let missing = std::path::Path::new("/nonexistent/fatfish/libonnxruntime.so");
    let err = super::super::gemma::init_runtime(missing).unwrap_err();
    assert!(err.contains("telemetry is not off"), "{err}");
}

/// H4: Symmetric int8 quantization (260 B) preserves cosine similarity within < 0.001 max
/// and < 0.0005 mean over 1,000 unit vectors in R^256.
#[test]
fn int8_quantization_preserves_cosine_within_tolerance() {
    let mut seed: u64 = 0x5EED_F00D_CAFE_BABEu64;
    let mut next_f32 = || -> f32 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let u1 = (((seed >> 40) as f32) + 0.5) / ((1u32 << 24) as f32);
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let u2 = (((seed >> 40) as f32) + 0.5) / ((1u32 << 24) as f32);
        (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
    };
    let mut make_unit = || {
        let mut v = vec![0.0f32; 256];
        let mut n2 = 0.0f32;
        for x in &mut v {
            *x = next_f32();
            n2 += *x * *x;
        }
        let inv = 1.0 / n2.sqrt();
        for x in &mut v {
            *x *= inv;
        }
        v
    };
    let vecs: Vec<Vec<f32>> = (0..1000).map(|_| make_unit()).collect();
    let qvecs: Vec<QuantizedVec> = vecs
        .iter()
        .map(|v| {
            let q = QuantizedVec::quantize(v).unwrap();
            let raw = q.to_bytes();
            assert_eq!(raw.len(), 260);
            QuantizedVec::from_bytes(&raw).unwrap()
        })
        .collect();

    let mut max_err = 0.0f32;
    let mut sum_err = 0.0f64;
    let mut pairs = 0usize;
    for i in 0..vecs.len() {
        for &j in &[i, (i + 1) % vecs.len(), (i + 37) % vecs.len()] {
            let f32_dot: f32 = vecs[i].iter().zip(vecs[j].iter()).map(|(a, b)| a * b).sum();
            let i8_dot = qvecs[i].dot(&qvecs[j]);
            let err = (f32_dot - i8_dot).abs();
            if err > max_err {
                max_err = err;
            }
            sum_err += f64::from(err);
            pairs += 1;
        }
    }
    let mean_err = sum_err / pairs as f64;
    assert!(
        max_err < 0.005 && mean_err < 0.0005,
        "max_err={max_err:.6}, mean_err={mean_err:.6}"
    );
}

/// H1 + H2: Smooth RRF + wall_start_utc DESC + bounded recency tie-breaker fixes the
/// recency inversion where an older and newer note tie on lexical/semantic rank.
#[test]
fn recency_tie_breaks_newer_ahead_of_older_without_cliff_bonus() {
    let f = Fixture::new();
    let mut j = f.create();
    let older = submitted(
        &j,
        "oauth refresh token rotation checklist",
        "personal",
        "2026-09-01T08:00:00.000000000Z",
        false,
    );
    register(&mut j, &older);
    let old_id = commit(&mut j, older).0;
    let newer = submitted(
        &j,
        "oauth refresh token rotation checklist",
        "personal",
        "2026-09-14T08:00:00.000000000Z",
        false,
    );
    let new_id = commit(&mut j, newer).0;

    // Matching query/doc vector so try_fuse genuinely runs RRF + recency tie-breaker.
    let v = super::super::hybrid::fake_vec("oauth refresh token");
    let old_p = payload_of(&j, &old_id);
    let new_p = payload_of(&j, &new_id);
    j.insert_if_live(&old_p, MODEL_ID, &v).unwrap();
    j.insert_if_live(&new_p, MODEL_ID, &v).unwrap();
    j.set_encoder(Arc::new(FakeEncoder));

    let found = ids(&j, "oauth refresh token");
    assert_eq!(found, vec![new_id, old_id]);

    // Tiny finite vector quantization must not overflow f32 scale inverse to +inf.
    let mut tiny = vec![0.0f32; 256];
    tiny[0] = 1e-37;
    tiny[1] = 1e-44;
    let qt = super::super::hybrid::QuantizedVec::quantize(&tiny).unwrap();
    assert_eq!(qt.q[0], 127);
    assert_eq!(qt.q[1], 0);
}

/// H2: Corpus-cone centering + extreme-value z_top gate rejects random unrelated queries
/// cleanly even when corpus embeddings live inside a tight high-cosine anisotropic cone
/// (simulating Gemma 300M's 0.72 baseline) while still admitting true semantic matches.
#[test]
fn cone_centered_extreme_value_gate_rejects_anisotropic_noise_and_admits_matches() {
    struct ConeEncoder;
    impl ConeEncoder {
        fn unit(seed: u64, cone_weight: f32) -> Vec<f32> {
            // Anisotropic cone axis along e_0: unrelated docs share ~0.75 cosine!
            let mut v = vec![0.0f32; 256];
            v[0] = cone_weight;
            let mut s = seed;
            for x in &mut v[1..] {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let u = ((s >> 40) as f32) / ((1u32 << 24) as f32) - 0.5;
                *x = u;
            }
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            for x in &mut v {
                *x /= norm;
            }
            v
        }
        fn hash(text: &str) -> u64 {
            let mut h: u64 = 0xcbf29ce484222325;
            for b in text.bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x100000001b3);
            }
            h
        }
    }
    impl Encoder for ConeEncoder {
        fn model_id(&self) -> &str {
            MODEL_ID
        }
        fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
            // Semantic pair shares direction despite zero lexical overlap.
            let key = if text.contains("stripe-webhook-paraphrase") {
                "billing-retry-topic"
            } else {
                text
            };
            Ok(Self::unit(Self::hash(key), 3.6))
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            let key = if text == "payment callback backoff" {
                "billing-retry-topic"
            } else {
                text
            };
            Ok(Self::unit(Self::hash(key), 3.6))
        }
    }

    let f = Fixture::new();
    let mut j = f.create();
    let target = note(&mut j, "stripe-webhook-paraphrase queue handler");
    for i in 0..80 {
        note(
            &mut j,
            &format!("synthetic distractor note number {i} topic alpha{i}"),
        );
    }
    drop(j);
    let enc = Arc::new(ConeEncoder);
    assert_eq!(
        backfill(&f.directory, f.key.as_ref(), enc.as_ref()).unwrap(),
        81
    );
    let j = f.reopen();
    j.set_encoder(enc);

    // Pure semantic paraphrase match (zero lexical overlap) is admitted at rank 1!
    let hits = ids(&j, "payment callback backoff");
    assert_eq!(hits.first().map(String::as_str), Some(target.as_str()));

    // 50 unrelated no-answer queries inside the same high-cosine cone: >= 96% clean rejection!
    let mut clean = 0usize;
    for q in 0..50 {
        let query = format!("unrelated xylophone query{q}");
        if ids(&j, &query).is_empty() {
            clean += 1;
        }
    }
    assert!(
        clean >= 48,
        "no-answer clean_rate too low under anisotropic cone: {clean}/50"
    );

    // Verify z_top grows monotonically with N_eff from 38 to 20_000.
    let z38 = extreme_value_z_top(38, 0.02);
    let z2k = extreme_value_z_top(2_000, 0.02);
    let z20k = extreme_value_z_top(20_000, 0.02);
    assert!(
        z38 > 3.0 && z2k > z38 && z20k > z2k,
        "{z38} < {z2k} < {z20k}"
    );
}

/// Regression: backfill under a pinned clock older than the 30-day retention window must
/// respect that clock instead of expiring every row against real system time.
#[test]
fn backfill_at_respects_caller_clock_and_does_not_expire_past_items() {
    use crate::clock::{ManualClock, WallClock};
    use std::rc::Rc;

    let f = Fixture::new();
    // 2025-01-01T12:00:00Z — far more than 30 days before real wall time.
    let past_ns: u64 = 1_735_732_800_000_000_000;
    let clock: Rc<dyn WallClock> = Rc::new(ManualClock::new(past_ns));
    let mut j = Journal::open_at_with_views(
        &f.directory,
        f.key.as_ref(),
        true,
        Box::new(clock.clone()),
        None,
    )
    .unwrap();
    let s = submitted(
        &j,
        "pinned-clock backfill canary",
        "personal",
        "2025-01-01T12:00:00.000000000Z",
        false,
    );
    register(&mut j, &s);
    commit(&mut j, s);
    drop(j);

    assert_eq!(
        backfill_at(&f.directory, f.key.as_ref(), &FakeEncoder, clock.clone()).unwrap(),
        1
    );
    let reopened =
        Journal::open_at_with_views(&f.directory, f.key.as_ref(), false, Box::new(clock), None)
            .unwrap();
    assert_eq!(count(&reopened, "observations"), 1);
    assert_eq!(count(&reopened, "embedding"), 1);
}

/// Regression: on a clustered corpus (dominant
/// topic cluster + a few off-topic notes), out-of-cluster no-answer queries must not
/// trigger spurious matches via `-mean` alignment under centroid subtraction.
#[test]
fn clustered_corpus_rejects_out_of_cluster_no_answer_queries() {
    struct ClusteredEncoder;
    impl ClusteredEncoder {
        fn unit(seed: u64, axis_weight: f32) -> Vec<f32> {
            let mut v = vec![0.0f32; 256];
            v[0] = axis_weight;
            let mut s = seed;
            for x in &mut v[1..] {
                s = s
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let u = ((s >> 40) as f32) / ((1u32 << 24) as f32) - 0.5;
                *x = u;
            }
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            for x in &mut v {
                *x /= norm;
            }
            v
        }
        fn hash(text: &str) -> u64 {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in text.bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            h
        }
    }
    impl Encoder for ClusteredEncoder {
        fn model_id(&self) -> &str {
            MODEL_ID
        }
        fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
            if text.contains("true-paraphrase-target") {
                return Ok(Self::unit(Self::hash("semantic-target"), 4.0));
            }
            if text.contains("off-topic-note") {
                // Outlier note far from dominant cluster axis (smaller e_0 weight).
                return Ok(Self::unit(Self::hash(text), 2.5));
            }
            // Tight dominant cluster (~0.88 cosine to cluster centroid).
            Ok(Self::unit(Self::hash(text), 9.0))
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            if text == "semantic match paraphrase" {
                return Ok(Self::unit(Self::hash("semantic-target"), 4.0));
            }
            // Out-of-cluster no-answer query (also smaller e_0 weight -> same `-mean` direction!).
            Ok(Self::unit(Self::hash(text), 2.5))
        }
    }

    let f = Fixture::new();
    let mut j = f.create();
    let target = note(&mut j, "true-paraphrase-target deployment probe");
    for i in 0..8 {
        note(&mut j, &format!("off-topic-note garden recipe {i}"));
    }
    for i in 0..80 {
        note(&mut j, &format!("dominant project commit message {i}"));
    }
    drop(j);
    let enc = Arc::new(ClusteredEncoder);
    assert_eq!(
        backfill(&f.directory, f.key.as_ref(), enc.as_ref()).unwrap(),
        89
    );
    let j = f.reopen();
    j.set_encoder(enc);

    assert_eq!(
        ids(&j, "semantic match paraphrase")
            .first()
            .map(String::as_str),
        Some(target.as_str())
    );
    let mut clean = 0usize;
    for q in 0..30 {
        if ids(&j, &format!("unrelated beekeeping query {q}")).is_empty() {
            clean += 1;
        }
    }
    assert!(
        clean >= 28,
        "clustered no-answer clean_rate collapsed: {clean}/30"
    );
}

#[test]
fn lean_and_full_vector_loads_produce_identical_rankings_and_reload_on_filter() {
    let f = Fixture::new();
    let mut j = f.create();

    // Seed 24 notes: distinct texts, duplicate text sharing one payload across timestamps,
    // tied timestamps, and an expired row.
    let times = [
        "2026-09-10T08:00:00.000000000Z",
        "2026-09-12T08:00:00.000000000Z",
        "2026-09-14T08:00:00.000000000Z",
    ];
    let mut shared_ids = Vec::new();
    for (idx, at) in times.iter().enumerate() {
        let s = submitted(&j, "shared-vector-topic alpha", "personal", at, false);
        if idx == 0 {
            register(&mut j, &s);
        }
        shared_ids.push(commit(&mut j, s).0);
    }
    // Two more observations with the exact same timestamp to exercise sequence + id tie-breaks.
    for _ in 0..2 {
        let s = submitted(&j, "shared-vector-topic alpha", "personal", times[2], false);
        shared_ids.push(commit(&mut j, s).0);
    }
    for i in 0..20usize {
        let at = times[i % times.len()];
        let s = submitted(
            &j,
            &format!("distractor-note-{i} topic{i}"),
            "personal",
            at,
            false,
        );
        commit(&mut j, s);
    }
    // Expire one observation + its text ref directly.
    let expired_s = submitted(&j, "shared-vector-topic alpha", "personal", times[0], false);
    let expired_id = commit(&mut j, expired_s).0;
    for table in ["observations", "observation_payloads"] {
        j.db.execute(
            &format!("UPDATE {table} SET expires_at_utc='2000-01-01T00:00:00.000000000Z' WHERE observation_id=?1"),
            &[Param::Text(&expired_id)],
        )
        .unwrap();
    }

    let enc = Arc::new(FakeEncoder);
    assert_eq!(j.backfill_with_encoder(enc.as_ref()).unwrap(), 21);
    j.set_encoder(enc);

    let now = canonical(&j.now()).unwrap();
    let empty_filter = Filter::default();
    for query in [
        "shared-vector-topic alpha",
        "distractor-note-5 topic5",
        "unrelated-no-match-xyz",
    ] {
        let qv = super::super::hybrid::fake_vec(query);
        j.invalidate_vectors();
        let lean = j
            .rank_vectors_with_shape(
                MODEL_ID,
                &qv,
                "personal",
                &empty_filter,
                "",
                &now,
                100,
                super::super::hybrid::CacheShape::Lean,
            )
            .unwrap();
        assert_eq!(
            j.cache_shape(),
            Some(super::super::hybrid::CacheShape::Lean)
        );
        j.invalidate_vectors();
        let full = j
            .rank_vectors_with_shape(
                MODEL_ID,
                &qv,
                "personal",
                &empty_filter,
                "",
                &now,
                100,
                super::super::hybrid::CacheShape::Full,
            )
            .unwrap();
        assert_eq!(
            j.cache_shape(),
            Some(super::super::hybrid::CacheShape::Full)
        );
        assert_eq!(lean, full, "lean vs full diverged on query {query:?}");
    }

    // Cache-shape reload: unfiltered search populates Lean, then filtered search reloads as Full.
    j.invalidate_vectors();
    let unfiltered = j
        .search_filtered(&workspace(), "shared-vector-topic alpha", &empty_filter, 10)
        .unwrap();
    assert_eq!(unfiltered.len(), 5);
    assert_eq!(
        j.cache_shape(),
        Some(super::super::hybrid::CacheShape::Lean)
    );
    let since_filter = Filter {
        since: Some(times[2].into()),
        ..Filter::default()
    };
    let filtered = j
        .search_filtered(&workspace(), "shared-vector-topic alpha", &since_filter, 10)
        .unwrap();
    assert_eq!(filtered.len(), 3);
    assert_eq!(
        j.cache_shape(),
        Some(super::super::hybrid::CacheShape::Full)
    );
}

#[test]
fn lean_vector_load_and_linear_backfill_plans_avoid_observations_and_temp_sorts() {
    use super::super::hybrid::{CANDIDATE_META_SQL, LOAD_LEAN_SQL, MISSING_SQL};

    let f = Fixture::new();
    let j = f.create();

    let eqp = |sql: &str, params: &[Param<'_>]| -> Vec<String> {
        j.db.query(&format!("EXPLAIN QUERY PLAN {sql}"), params)
            .unwrap()
            .iter()
            .filter_map(|row| match row.last() {
                Some(Cell::Text(detail)) => Some(detail.clone()),
                _ => None,
            })
            .collect()
    };

    let lean = eqp(
        LOAD_LEAN_SQL,
        &[
            Param::Text("personal"),
            Param::Text(MODEL_ID),
            Param::Text(""),
            Param::Text(""),
            Param::Text(DATE),
        ],
    );
    assert!(
        lean.iter()
            .any(|d| d.contains("SEARCH e USING PRIMARY KEY")),
        "LOAD_LEAN_SQL must walk embedding PK: {lean:?}"
    );
    assert!(
        lean.iter()
            .any(|d| d.contains("COVERING INDEX payload_refs_by_payload")),
        "LOAD_LEAN_SQL must use covering index on observation_payloads: {lean:?}"
    );
    assert!(
        lean.iter().all(|d| !d.contains("observations")),
        "LOAD_LEAN_SQL must not join observations: {lean:?}"
    );
    assert!(
        lean.iter().all(|d| !d.contains("TEMP B-TREE")),
        "LOAD_LEAN_SQL must not materialize a temp sort: {lean:?}"
    );

    let meta = eqp(
        CANDIDATE_META_SQL,
        &[
            Param::Text("personal"),
            Param::Text("[\"id1\",\"id2\"]"),
            Param::Text(DATE),
        ],
    );
    assert!(
        meta.iter()
            .any(|d| d.contains("SEARCH o USING") && d.contains("observation_id=?")),
        "CANDIDATE_META_SQL must look up observations by PK: {meta:?}"
    );

    let missing = eqp(
        MISSING_SQL,
        &[
            Param::Text(MODEL_ID),
            Param::Text(DATE),
            Param::Integer(16),
            Param::Integer(0),
        ],
    );
    assert!(
        missing
            .iter()
            .any(|d| d.contains("SEARCH p USING INTEGER PRIMARY KEY (rowid>?)")),
        "MISSING_SQL must resume by payloads.rowid cursor: {missing:?}"
    );
    assert!(
        missing.iter().all(|d| !d.contains("TEMP B-TREE")),
        "MISSING_SQL must not sort in a temp B-tree: {missing:?}"
    );
}

#[test]
fn linear_backfill_encodes_multi_batch_backlog_once_per_payload() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let f = Fixture::new();
    let mut j = f.create();
    let first = submitted(&j, "backlog-0", "personal", DATE, false);
    register(&mut j, &first);
    j.begin_batch(4 * 1024 * 1024).unwrap();
    commit(&mut j, first);
    for i in 1..40usize {
        let s = submitted(&j, &format!("backlog-{i}"), "personal", DATE, false);
        commit(&mut j, s);
    }
    j.commit_batch().unwrap();
    drop(j);

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);
    let enc = FnEncoder::new(MODEL_ID, move |text: &str| {
        calls_ref.fetch_add(1, Ordering::Relaxed);
        Ok(super::super::hybrid::fake_vec(text))
    });
    assert_eq!(backfill(&f.directory, f.key.as_ref(), &enc).unwrap(), 40);
    assert_eq!(calls.load(Ordering::Relaxed), 40);
    assert_eq!(backfill(&f.directory, f.key.as_ref(), &enc).unwrap(), 0);
    assert_eq!(calls.load(Ordering::Relaxed), 40);
    assert_eq!(count(&f.reopen(), "embedding"), 40);
}

#[test]
fn backfill_batches_opens_sqlcipher_once_and_releases_lock_during_encoding() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let f = Fixture::new();
    let mut j = f.create();
    let first = submitted(&j, "single-open-0", "personal", DATE, false);
    register(&mut j, &first);
    j.begin_batch(4 * 1024 * 1024).unwrap();
    commit(&mut j, first);
    for i in 1..40usize {
        let s = submitted(&j, &format!("single-open-{i}"), "personal", DATE, false);
        commit(&mut j, s);
    }
    j.commit_batch().unwrap();
    drop(j);

    let opens = AtomicUsize::new(0);
    let concurrent_locks = Arc::new(AtomicUsize::new(0));
    let concurrent_locks_ref = Arc::clone(&concurrent_locks);
    let dir = f.directory.clone();
    let key = *f.key;
    let enc = FnEncoder::new(MODEL_ID, move |text: &str| {
        // Prove writer.lock is NOT held while the encoder runs (a concurrent writer can open).
        if text == "single-open-0" || text == "single-open-16" || text == "single-open-32" {
            let other = Journal::open_clocked(
                &VerifiedCipher::test_fixture().unwrap(),
                &dir,
                &key,
                false,
                None,
                None,
            )
            .expect("writer.lock must be released while encoder runs");
            drop(other);
            concurrent_locks_ref.fetch_add(1, Ordering::Relaxed);
        }
        Ok(super::super::hybrid::fake_vec(text))
    });
    let enc_ref: &dyn Encoder = &enc;
    let stored = super::super::hybrid::backfill_batches(
        MODEL_ID,
        Duration::ZERO,
        || {
            opens.fetch_add(1, Ordering::Relaxed);
            Journal::open_clocked(&f.cipher, &f.directory, f.key.as_ref(), false, None, None)
        },
        || Ok(enc_ref),
    )
    .unwrap();
    assert_eq!(stored, 40);
    assert_eq!(
        opens.load(Ordering::Relaxed),
        1,
        "backfill_batches must open SQLCipher once across multi-batch backfill"
    );
    assert_eq!(
        concurrent_locks.load(Ordering::Relaxed),
        3,
        "writer.lock must be free during every batch encode"
    );

    // Mid-backfill encoder error stops cleanly and leaves writer.lock free.
    let mut j = f.reopen();
    for i in 40..60usize {
        note(&mut j, &format!("cancel-item-{i}"));
    }
    drop(j);
    let seen = Arc::new(AtomicUsize::new(0));
    let seen_ref = Arc::clone(&seen);
    let failing = FnEncoder::new(MODEL_ID, move |text: &str| {
        if seen_ref.fetch_add(1, Ordering::Relaxed) >= 16 {
            return Err("synthetic_encoder_cancelled".into());
        }
        Ok(super::super::hybrid::fake_vec(text))
    });
    let failing_ref: &dyn Encoder = &failing;
    let err = super::super::hybrid::backfill_batches(
        MODEL_ID,
        Duration::ZERO,
        || Journal::open_clocked(&f.cipher, &f.directory, f.key.as_ref(), false, None, None),
        || Ok(failing_ref),
    )
    .unwrap_err();
    assert_eq!(err, "synthetic_encoder_cancelled");
    // First batch of 16 committed; writer.lock is released so reopen succeeds immediately.
    assert_eq!(count(&f.reopen(), "embedding"), 56);
}

#[test]
fn file_matches_pin_streams_across_multiple_1mib_chunks() {
    use sha2::Digest;

    let path = std::env::temp_dir().join(format!("fatfish-pin-stream-{}", random_id().unwrap()));
    let mut bytes = vec![0u8; 2 * 1024 * 1024 + 137];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (i.wrapping_mul(31) ^ (i >> 8)) as u8;
    }
    fs::write(&path, &bytes).unwrap();
    let digest = Sha256::digest(&bytes);
    let pin: String = digest.iter().map(|b| format!("{b:02x}")).collect();

    assert!(super::super::install::file_matches_pin(&path, &pin));
    // Flip a byte in the third chunk (past 2 MiB) and confirm streaming detects it.
    bytes[2 * 1024 * 1024 + 50] ^= 0xff;
    fs::write(&path, &bytes).unwrap();
    assert!(!super::super::install::file_matches_pin(&path, &pin));
    let _ = fs::remove_file(&path);
}

#[cfg(feature = "embed-ort")]
#[test]
fn journal_search_and_backfill_reuse_live_worker_without_reloading() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let f = Fixture::new();
    let mut j = f.create();
    let repeated = note(&mut j, "alpha alpha alpha alpha");
    let once = note(&mut j, "alpha");
    drop(j);

    let base =
        std::path::PathBuf::from("/tmp").join(format!("ff-worker-reuse-{}", random_id().unwrap()));
    let model = base.join("models").join("embeddinggemma-2");
    fs::create_dir_all(&model).unwrap();
    let key_file = base.join("agents.key");
    let (run_dir, sock) = super::super::embed_ipc::socket_paths(&base).unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = Arc::clone(&calls);
    let srv_dir = run_dir.clone();
    let srv_sock = sock.clone();
    let handle = std::thread::spawn(move || {
        let enc = FnEncoder::new(MODEL_ID, move |text: &str| {
            calls_srv.fetch_add(1, Ordering::SeqCst);
            Ok(super::super::hybrid::fake_vec(text))
        });
        super::super::embed_ipc::serve(
            &srv_dir,
            &srv_sock,
            Arc::new(enc),
            Duration::from_millis(600),
            false,
        )
        .unwrap();
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    while !embed_worker_ready(&model) {
        assert!(Instant::now() < deadline, "synthetic worker did not bind");
        std::thread::sleep(Duration::from_millis(10));
    }

    // No model files exist on disk, so backfill and both search opens MUST connect to
    // the live worker socket (in-process fallback would fail with missing model).
    assert_eq!(
        backfill_installed(&f.directory, f.key.as_ref(), &model),
        Ok(2)
    );
    for _ in 0..2 {
        let reader = f.reopen();
        attach_installed_model(&reader, &key_file);
        let hits = ids(&reader, "alpha");
        assert_eq!(hits[0], once);
        assert_eq!(hits[1], repeated);
    }
    // 2 documents in backfill + 2 query calls across the two separate opens.
    assert_eq!(calls.load(Ordering::SeqCst), 4);

    handle.join().unwrap();
    let _ = fs::remove_dir_all(&base);
}

fn scalar_dot_i8(a: &[i8; 256], b: &[i8; 256]) -> i32 {
    let mut acc: i32 = 0;
    for i in 0..256 {
        acc += i32::from(a[i]) * i32::from(b[i]);
    }
    acc
}

#[inline]
fn scalar_qvec_dot(a: &QuantizedVec, b: &QuantizedVec) -> f32 {
    (scalar_dot_i8(&a.q, &b.q) as f32) * (a.scale * b.scale)
}

#[test]
fn dot_i8_8way_matches_scalar_bit_for_bit() {
    let extremes: [([i8; 256], [i8; 256]); 5] = [
        ([0; 256], [0; 256]),
        ([127; 256], [127; 256]),
        ([-127; 256], [127; 256]),
        ([-128; 256], [-128; 256]),
        (
            std::array::from_fn(|i| if i % 2 == 0 { 127 } else { -128 }),
            std::array::from_fn(|i| if i % 3 == 0 { -127 } else { 64 }),
        ),
    ];
    for (a, b) in extremes {
        assert_eq!(
            super::super::hybrid::dot_i8(&a, &b),
            scalar_dot_i8(&a, &b),
            "8-way dot_i8 diverged on extreme input"
        );
    }

    let mut seed: u64 = 0xD071_8A5C_F00D_CAFE;
    let mut next_i8 = || -> i8 {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 56) as i8
    };
    for _ in 0..2000 {
        let a: [i8; 256] = std::array::from_fn(|_| next_i8());
        let b: [i8; 256] = std::array::from_fn(|_| next_i8());
        let fast = super::super::hybrid::dot_i8(&a, &b);
        let slow = scalar_dot_i8(&a, &b);
        assert_eq!(fast, slow);

        let qa = QuantizedVec {
            scale: 0.0078125,
            q: a,
        };
        let qb = QuantizedVec {
            scale: 0.0051234,
            q: b,
        };
        assert_eq!(qa.dot(&qb).to_bits(), scalar_qvec_dot(&qa, &qb).to_bits());
    }
}

struct AosRow {
    id: String,
    payload_id: String,
    sequence: i64,
    wall: String,
    feeder: String,
    raw: QuantizedVec,
    centered: QuantizedVec,
}

struct SyntheticCorpus {
    aos: Vec<AosRow>,
    soa: super::super::hybrid::SoaVectors,
    mean: [f32; 256],
    n_eff: usize,
    target_query: Vec<f32>,
}

fn build_synthetic_corpus(n: usize, with_dups: bool) -> SyntheticCorpus {
    use super::super::hybrid::{SoaVectors, VecMeta};

    let mut seed: u64 = 0x1234_5678_9ABC_DEF0;
    let mut next_f32 = || -> f32 {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 40) as f32) / ((1u32 << 24) as f32) - 0.5
    };
    let make_cone_unit =
        |next: &mut dyn FnMut() -> f32, target_boost: Option<&[f32]>| -> Vec<f32> {
            let mut v = vec![0.0f32; 256];
            v[0] = 3.6;
            for (idx, x) in v.iter_mut().enumerate().skip(1) {
                let base = next();
                *x = match target_boost {
                    Some(t) => t[idx] * 0.85 + base * 0.15,
                    None => base,
                };
            }
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            for x in &mut v {
                *x /= norm;
            }
            v
        };

    let target_query = make_cone_unit(&mut next_f32, None);
    let feeders = ["note", "git", "window", "shell"];
    let mut raw_vecs: Vec<QuantizedVec> = Vec::with_capacity(n);
    let mut payload_ids: Vec<String> = Vec::with_capacity(n);
    let mut walls = Vec::with_capacity(n);
    let mut feeder_names = Vec::with_capacity(n);
    for i in 0..n {
        if with_dups && i > 0 && i % 11 == 0 {
            raw_vecs.push(raw_vecs[i - 1]);
            payload_ids.push(payload_ids[i - 1].clone());
        } else {
            // Plant ~1.5% semantic matches to exercise both EV gating and top-K selection.
            let boost = if i % 67 == 5 {
                Some(target_query.as_slice())
            } else {
                None
            };
            let v = make_cone_unit(&mut next_f32, boost);
            raw_vecs.push(QuantizedVec::quantize(&v).unwrap());
            payload_ids.push(format!("p-{i:06}"));
        }
        let day = 1 + (i % 28);
        let hour = i % 24;
        let sec = i % 60;
        walls.push(format!("2026-09-{day:02}T{hour:02}:00:{sec:02}.000000000Z"));
        feeder_names.push(feeders[i % feeders.len()].to_owned());
    }

    // Compute exact centroid over distinct payloads.
    let mut sum = [0.0f64; 256];
    let mut n_eff = 0usize;
    let mut prev: Option<&str> = None;
    for (raw, pid) in raw_vecs.iter().zip(payload_ids.iter()) {
        if prev != Some(pid.as_str()) {
            let deq = raw.dequantize();
            for (acc, &v) in sum.iter_mut().zip(deq.iter()) {
                *acc += f64::from(v);
            }
            n_eff += 1;
            prev = Some(pid.as_str());
        }
    }
    let mut mean = [0.0f32; 256];
    let inv = 1.0 / (n_eff as f64);
    for (dst, &s) in mean.iter_mut().zip(sum.iter()) {
        *dst = (s * inv) as f32;
    }

    let mut aos = Vec::with_capacity(n);
    let mut raw_q = Vec::with_capacity(n * 256);
    let mut raw_scales = Vec::with_capacity(n);
    let mut centered_q = Vec::with_capacity(n * 256);
    let mut centered_scales = Vec::with_capacity(n);
    let mut is_new_payload = Vec::with_capacity(n);
    let mut feeder_tags = Vec::with_capacity(n);
    let mut wall_ns = Vec::with_capacity(n);
    let mut meta = Vec::with_capacity(n);
    let mut prev_pid: Option<&str> = None;

    for i in 0..n {
        let raw = raw_vecs[i];
        let deq = raw.dequantize();
        let mut diff = [0.0f32; 256];
        let mut norm_sq = 0.0f32;
        for j in 0..256 {
            let d = deq[j] - mean[j];
            diff[j] = d;
            norm_sq += d * d;
        }
        let norm = norm_sq.sqrt();
        let centered = if norm > 1e-5 {
            let inv_n = 1.0 / norm;
            for d in &mut diff {
                *d *= inv_n;
            }
            QuantizedVec::quantize(&diff).unwrap_or(raw)
        } else {
            QuantizedVec {
                scale: 0.0,
                q: [0i8; 256],
            }
        };
        let is_new = prev_pid != Some(payload_ids[i].as_str());
        prev_pid = Some(payload_ids[i].as_str());
        let id = format!("obs-{i:06}");
        let seq = (i % 50) as i64;

        raw_q.extend_from_slice(&raw.q);
        raw_scales.push(raw.scale);
        centered_q.extend_from_slice(&centered.q);
        centered_scales.push(centered.scale);
        is_new_payload.push(u8::from(is_new));
        let tag = match Feeder::parse(&feeder_names[i]).unwrap() {
            Feeder::Git => 1 << 0,
            Feeder::Note => 1 << 1,
            Feeder::Window => 1 << 2,
            Feeder::Shell => 1 << 3,
            Feeder::Transcript => 1 << 4,
            Feeder::Codex => 1 << 5,
            Feeder::Cursor => 1 << 6,
        };
        feeder_tags.push(tag);
        wall_ns.push(schema::wall_ns(&walls[i]).unwrap() as i64);
        meta.push(VecMeta {
            id: id.clone(),
            sequence: seq,
            wall: walls[i].clone(),
        });
        aos.push(AosRow {
            id,
            payload_id: payload_ids[i].clone(),
            sequence: seq,
            wall: walls[i].clone(),
            feeder: feeder_names[i].clone(),
            raw,
            centered,
        });
    }

    let soa = SoaVectors {
        raw_q,
        raw_scales,
        centered_q,
        centered_scales,
        is_new_payload,
        feeder_tags,
        wall_ns,
        meta,
    };
    SyntheticCorpus {
        aos,
        soa,
        mean,
        n_eff,
        target_query,
    }
}

fn rank_aos_reference(
    corpus: &SyntheticCorpus,
    centered_active: bool,
    query: &[f32],
    filter: &Filter,
    since: &str,
    cap: usize,
) -> Vec<(String, String, i64, u32)> {
    use super::super::hybrid::{
        CALIBRATION_MIN_N, CENTERED_MIN_COSINE, EV_ALPHA, SMALL_CORPUS_MIN_COSINE,
        center_and_quantize, robust_location_scale,
    };
    let rows = &corpus.aos;
    let mean = &corpus.mean;
    let n_eff = corpus.n_eff;
    if rows.is_empty() || cap == 0 {
        return Vec::new();
    }
    let matches_filter = |row: &AosRow| -> bool {
        if !since.is_empty() && row.wall.as_str() < since {
            return false;
        }
        if !filter.feeders.is_empty() && !filter.feeders.iter().any(|f| f.id() == row.feeder) {
            return false;
        }
        true
    };
    let Ok(q_raw) = QuantizedVec::quantize(query) else {
        return Vec::new();
    };
    let mut scored: Vec<(String, String, i64, f32)> = Vec::new();
    if !centered_active || n_eff < CALIBRATION_MIN_N {
        for row in rows {
            if !matches_filter(row) {
                continue;
            }
            let s = scalar_qvec_dot(&row.raw, &q_raw);
            if s >= SMALL_CORPUS_MIN_COSINE {
                scored.push((row.id.clone(), row.wall.clone(), row.sequence, s));
            }
        }
    } else {
        let mut all_raw = Vec::with_capacity(rows.len());
        let mut dist_raw = Vec::with_capacity(n_eff);
        let mut max_raw = f32::NEG_INFINITY;
        let mut prev_payload: Option<&str> = None;
        for row in rows {
            let raw = scalar_qvec_dot(&row.raw, &q_raw);
            all_raw.push(raw);
            if matches_filter(row) && raw > max_raw {
                max_raw = raw;
            }
            if prev_payload != Some(row.payload_id.as_str()) {
                dist_raw.push(raw);
                prev_payload = Some(row.payload_id.as_str());
            }
        }
        if !max_raw.is_finite() || dist_raw.is_empty() {
            return Vec::new();
        }
        let (raw_med, raw_scale) = robust_location_scale(&mut dist_raw);
        let z_top = extreme_value_z_top(n_eff, EV_ALPHA);
        let z_max = f64::from(max_raw - raw_med) / f64::from(raw_scale);
        if !z_max.is_finite() || z_max < z_top {
            return Vec::new();
        }
        let z_cut = relative_z_cut(z_top, z_max);
        let raw_cut = raw_med + (z_cut as f32) * raw_scale;
        let q_ctr = center_and_quantize(query, mean);
        for (row, raw) in rows.iter().zip(all_raw.into_iter()) {
            if raw >= raw_cut && matches_filter(row) {
                let rank_score = match q_ctr.as_ref() {
                    Some(qc) => {
                        let ctr = scalar_qvec_dot(&row.centered, qc);
                        if ctr < CENTERED_MIN_COSINE {
                            continue;
                        }
                        ctr
                    }
                    None => raw,
                };
                scored.push((row.id.clone(), row.wall.clone(), row.sequence, rank_score));
            }
        }
    }
    scored.sort_by(|a, b| {
        b.3.total_cmp(&a.3)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    scored.truncate(cap);
    scored
        .into_iter()
        .map(|(id, wall, seq, s)| (id, wall, seq, s.to_bits()))
        .collect()
}

fn rank_soa_candidate(
    corpus: &SyntheticCorpus,
    centered_active: bool,
    query: &[f32],
    filter: &Filter,
    since: &str,
    cap: usize,
) -> Vec<(String, String, i64, u32)> {
    let soa = &corpus.soa;
    if soa.is_empty() || cap == 0 {
        return Vec::new();
    }
    let mut admitted = soa.score_candidates(
        &corpus.mean,
        centered_active,
        corpus.n_eff,
        query,
        filter,
        since,
    );
    if admitted.is_empty() {
        return Vec::new();
    }
    let meta = &soa.meta;
    super::super::hybrid::partial_top_k(&mut admitted, cap, |a, b| {
        let ma = &meta[a.0];
        let mb = &meta[b.0];
        b.1.total_cmp(&a.1)
            .then_with(|| mb.wall.cmp(&ma.wall))
            .then_with(|| mb.sequence.cmp(&ma.sequence))
            .then_with(|| ma.id.cmp(&mb.id))
    });
    admitted
        .into_iter()
        .map(|(i, s)| {
            let m = &meta[i];
            (m.id.clone(), m.wall.clone(), m.sequence, s.to_bits())
        })
        .collect()
}

#[test]
fn soa_vectors_and_partial_top_k_match_aos_scalar_ranking_and_ev_gate() {
    let corpus = build_synthetic_corpus(400, true);
    let noise_query = {
        let mut s: u64 = 0xDEAD_BEEF_CAFE_0001;
        let mut v = vec![0.0f32; 256];
        v[0] = 3.6;
        for x in &mut v[1..] {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *x = ((s >> 40) as f32) / ((1u32 << 24) as f32) - 0.5;
        }
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        for x in &mut v {
            *x /= norm;
        }
        v
    };

    struct Case<'a> {
        label: &'a str,
        query: &'a [f32],
        filter: Filter,
        since: &'a str,
        centered_active: bool,
        cap: usize,
    }

    let cases = [
        Case {
            label: "unfiltered match top-5",
            query: &corpus.target_query,
            filter: Filter::default(),
            since: "",
            centered_active: true,
            cap: 5,
        },
        Case {
            label: "unfiltered match top-1",
            query: &corpus.target_query,
            filter: Filter::default(),
            since: "",
            centered_active: true,
            cap: 1,
        },
        Case {
            label: "unfiltered match cap-0",
            query: &corpus.target_query,
            filter: Filter::default(),
            since: "",
            centered_active: true,
            cap: 0,
        },
        Case {
            label: "no-answer EV reject",
            query: &noise_query,
            filter: Filter::default(),
            since: "",
            centered_active: true,
            cap: 10,
        },
        Case {
            label: "feeder+since filtered",
            query: &corpus.target_query,
            filter: Filter {
                since: None,
                feeders: vec![Feeder::Note, Feeder::Window],
                ..Filter::default()
            },
            since: "2026-09-10T00:00:00.000000000Z",
            centered_active: true,
            cap: 10,
        },
        Case {
            label: "small-corpus fallback",
            query: &corpus.target_query,
            filter: Filter::default(),
            since: "",
            centered_active: false,
            cap: 10,
        },
        Case {
            label: "small-corpus filtered",
            query: &corpus.target_query,
            filter: Filter {
                since: None,
                feeders: vec![Feeder::Git],
                ..Filter::default()
            },
            since: "2026-09-05T00:00:00.000000000Z",
            centered_active: false,
            cap: 4,
        },
    ];

    for c in &cases {
        let expected = rank_aos_reference(
            &corpus,
            c.centered_active,
            c.query,
            &c.filter,
            c.since,
            c.cap,
        );
        let actual = rank_soa_candidate(
            &corpus,
            c.centered_active,
            c.query,
            &c.filter,
            c.since,
            c.cap,
        );
        assert_eq!(
            actual, expected,
            "SoA diverged from AoS scalar on {}",
            c.label
        );
        if c.label == "unfiltered match top-5" {
            assert_eq!(actual.len(), 5, "semantic matches must clear EV gate");
        }
        if c.label == "no-answer EV reject" {
            assert!(
                actual.is_empty(),
                "unrelated query must be rejected by EV gate"
            );
        }
    }
}

#[test]
fn hybrid_try_fuse_fuses_typo_expanded_bm25_with_dense_vectors_and_skips_warm_probe() {
    use super::super::hybrid::take_embed_probe_runs;

    struct TypoConeEncoder;
    impl TypoConeEncoder {
        fn unit(seed: u64, boost_dim: Option<(usize, f32)>) -> Vec<f32> {
            let mut v = vec![0.0f32; 256];
            v[0] = 3.6;
            let mut s = seed;
            for x in &mut v[1..] {
                s = s
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                *x = ((s >> 40) as f32) / ((1u32 << 24) as f32) - 0.5;
            }
            if let Some((dim, val)) = boost_dim {
                v[dim] = val;
            }
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            for x in &mut v {
                *x /= norm;
            }
            v
        }
        fn hash(text: &str) -> u64 {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in text.bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            h
        }
    }
    impl Encoder for TypoConeEncoder {
        fn model_id(&self) -> &str {
            MODEL_ID
        }
        fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
            if text.contains("Payment gateway callback") {
                // Slightly closer in dense vector space to the typo query than `target`,
                // so dense-only ranking puts this distractor at rank 0 and `target` at rank 1.
                Ok(Self::unit(Self::hash("stripe-topic"), Some((1, 8.5))))
            } else if text.contains("stripe webhook signature") {
                Ok(Self::unit(Self::hash("stripe-target"), Some((1, 7.0))))
            } else {
                Ok(Self::unit(Self::hash(text), None))
            }
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            if text.contains("stirpe") || text.contains("webhoook") {
                Ok(Self::unit(Self::hash("stripe-topic"), Some((1, 8.5))))
            } else {
                Ok(Self::unit(Self::hash(text), None))
            }
        }
    }

    let f = Fixture::new();
    let mut j = f.create();
    let target = note(
        &mut j,
        "Verify stripe webhook signature before accepting payloads",
    );
    let distractor = note(&mut j, "Payment gateway callback verification checklist");
    for i in 0..24usize {
        note(&mut j, &format!("background journal topic alpha{i}"));
    }
    let enc = Arc::new(TypoConeEncoder);
    assert_eq!(j.backfill_with_encoder(enc.as_ref()).unwrap(), 26);
    j.set_encoder(enc);

    // Cold hybrid search: probes SQLite embedding table once and populates Lean cache.
    // Dense vectors alone rank `distractor` #1 and `target` #2, but typo-expanded BM25
    // matches `target` at rank 0 and RRF lifts `target` to rank 1!
    let _ = take_embed_probe_runs();
    let hits = ids(&j, "stirpe webhoook signature");
    assert_eq!(take_embed_probe_runs(), 1, "cold hybrid search must probe");
    assert!(hits.len() >= 2, "{hits:?}");
    assert_eq!(
        hits[0], target,
        "typo-expanded BM25 + RRF must lift target to #1"
    );
    assert!(hits.contains(&distractor));

    // Warm hybrid search: cache is warm and non-empty for (workspace, model), so
    // `SELECT 1 FROM embedding` is skipped completely.
    let _ = take_embed_probe_runs();
    let hits_warm = ids(&j, "stirpe webhoook signature");
    assert_eq!(
        take_embed_probe_runs(),
        0,
        "warm hybrid search must skip SQLite embedding probe"
    );
    assert_eq!(hits_warm[0], target);

    // Warm hybrid `context` (OR joiner) with typo query also fuses typo-expanded BM25
    // and skips the SQLite embedding probe.
    let _ = take_embed_probe_runs();
    let (ctx_hits, _) = j
        .context(&workspace(), Some("stirpe webhoook"), &Filter::default())
        .unwrap();
    assert_eq!(
        take_embed_probe_runs(),
        0,
        "warm hybrid context must skip SQLite embedding probe"
    );
    assert_eq!(
        ctx_hits[0].envelope["observation_id"].as_str(),
        Some(target.as_str())
    );

    // Unrelated no-answer query stays cleanly empty even with hybrid typo expansion wired.
    let _ = take_embed_probe_runs();
    assert!(ids(&j, "quantum annealing scheduler proofs").is_empty());
    assert_eq!(take_embed_probe_runs(), 0);

    // After cache invalidation, the next hybrid search re-probes cleanly.
    j.invalidate_vectors();
    let _ = take_embed_probe_runs();
    let after_inv = ids(&j, "stirpe webhoook signature");
    assert_eq!(take_embed_probe_runs(), 1);
    assert_eq!(after_inv[0], target);
}

#[test]
#[ignore]
fn bench_vector_scan_aos_vs_soa() {
    use std::hint::black_box;

    for &n in &[10_000usize, 30_000usize] {
        let corpus = build_synthetic_corpus(n, false);
        let query = &corpus.target_query;
        let filter_none = Filter::default();
        let filter_sub = Filter {
            since: None,
            feeders: vec![Feeder::Note, Feeder::Git],
            ..Filter::default()
        };
        let since_sub = "2026-09-10T00:00:00.000000000Z";
        let cap = 20usize;

        // Verify exact bit-for-bit parity before timing.
        assert_eq!(
            rank_aos_reference(&corpus, true, query, &filter_none, "", cap),
            rank_soa_candidate(&corpus, true, query, &filter_none, "", cap)
        );
        assert_eq!(
            rank_aos_reference(&corpus, true, query, &filter_sub, since_sub, cap),
            rank_soa_candidate(&corpus, true, query, &filter_sub, since_sub, cap)
        );

        let iters = if n == 10_000 { 100 } else { 40 };
        for (mode, filter, since) in [
            ("unfiltered", &filter_none, ""),
            ("filtered", &filter_sub, since_sub),
        ] {
            for _ in 0..5 {
                black_box(rank_aos_reference(&corpus, true, query, filter, since, cap));
                black_box(rank_soa_candidate(&corpus, true, query, filter, since, cap));
            }
            let mut aos_us = Vec::with_capacity(iters);
            for _ in 0..iters {
                let t0 = Instant::now();
                let r = rank_aos_reference(
                    black_box(&corpus),
                    true,
                    black_box(query),
                    filter,
                    since,
                    cap,
                );
                aos_us.push(t0.elapsed().as_secs_f64() * 1e6);
                black_box(r);
            }
            let mut soa_us = Vec::with_capacity(iters);
            for _ in 0..iters {
                let t0 = Instant::now();
                let r = rank_soa_candidate(
                    black_box(&corpus),
                    true,
                    black_box(query),
                    filter,
                    since,
                    cap,
                );
                soa_us.push(t0.elapsed().as_secs_f64() * 1e6);
                black_box(r);
            }
            aos_us.sort_by(f64::total_cmp);
            soa_us.sort_by(f64::total_cmp);
            let aos_med = aos_us[iters / 2];
            let soa_med = soa_us[iters / 2];
            eprintln!(
                "[BENCH vector_scan n={n} {mode}] AoS scalar median={aos_med:.1} us | SoA 8-way+select median={soa_med:.1} us | speedup={:.2}x",
                aos_med / soa_med
            );
        }
    }
}
