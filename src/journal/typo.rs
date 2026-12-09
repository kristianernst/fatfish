//! Zero-dependency lexical typo expansion for 0-hit FTS5 queries.
//!
//! Only invoked when an exact/prefix FTS5 search returns zero hits, so normal
//! queries incur 0.0 ms overhead. Candidate terms are pre-filtered by char
//! length, leading character, and a 128-bit unary character-multiset bit
//! signature (zero false negatives) before exact bounded Damerau-Levenshtein.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use zeroize::Zeroizing;

use crate::storage::{Cell, Connection, Param};

const MIN_TERM_LEN: usize = 4;
const MAX_TERM_LEN: usize = 24;
const MAX_DIST_LONG: usize = 2;
const MAX_CAND_LEN: usize = MAX_TERM_LEN + MAX_DIST_LONG;
const MAX_EXPANSIONS: usize = 3;
const VOCAB_PAGE: i64 = 500;
const VOCAB_MAX_PAGES: usize = 20;
const FALLBACK_PAGE: i64 = 200;
const FALLBACK_MAX_ROWS: usize = 2_000;
const FALLBACK_BODY_PREFIX_CHARS: usize = 32_768;
const FALLBACK_MAX_TERMS: usize = 16_384;

/// Maximum Damerau-Levenshtein edit distance permitted for a query term of `len` chars.
#[inline]
pub(super) fn max_edit_distance(len: usize) -> Option<usize> {
    match len {
        MIN_TERM_LEN..=7 => Some(1),
        8..=MAX_TERM_LEN => Some(MAX_DIST_LONG),
        _ => None,
    }
}

/// 128-bit unary character-multiset signature (32 buckets x 4 bits, capped at 4).
///
/// For any two strings with Damerau-Levenshtein distance `<= d`:
///   `(sig(a) & !sig(b)).count_ones() <= d` AND `(sig(b) & !sig(a)).count_ones() <= d`.
#[inline]
pub(super) fn multiset_sig(chars: &[char]) -> u128 {
    let mut sig = 0u128;
    for &ch in chars {
        let bucket = match ch {
            'a'..='z' => (ch as u32) - ('a' as u32),
            _ => 26 + ((ch as u32) % 6),
        };
        let shift = bucket * 4;
        let lane = ((sig >> shift) & 0xf) as u8;
        let next = (lane << 1) | 1;
        sig |= u128::from(next & 0xf) << shift;
    }
    sig
}

#[inline]
pub(super) fn sig_within_dist(a: u128, b: u128, max_dist: u32) -> bool {
    (a & !b).count_ones() <= max_dist && (b & !a).count_ones() <= max_dist
}

/// Bounded Optimal String Alignment (Damerau-Levenshtein) distance on stack arrays.
pub(super) fn bounded_damerau(a: &[char], b: &[char], max_dist: usize) -> Option<usize> {
    let m = a.len();
    let n = b.len();
    if m > MAX_CAND_LEN || n > MAX_CAND_LEN || m.abs_diff(n) > max_dist {
        return None;
    }
    let cap = (max_dist + 1) as u8;
    let mut prev2 = [cap; MAX_CAND_LEN + 1];
    let mut prev1 = [cap; MAX_CAND_LEN + 1];
    for (j, slot) in prev1.iter_mut().enumerate().take(n + 1) {
        *slot = (j as u8).min(cap);
    }
    for i in 1..=m {
        let mut curr = [cap; MAX_CAND_LEN + 1];
        curr[0] = (i as u8).min(cap);
        let mut row_min = curr[0];
        let lo = i.saturating_sub(max_dist).max(1);
        let hi = (i + max_dist).min(n);
        for j in lo..=hi {
            let cost = u8::from(a[i - 1] != b[j - 1]);
            let mut d = (prev1[j] + 1).min(curr[j - 1] + 1).min(prev1[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(prev2[j - 2] + 1);
            }
            let clamped = d.min(cap);
            curr[j] = clamped;
            if clamped < row_min {
                row_min = clamped;
            }
        }
        if usize::from(row_min) > max_dist {
            return None;
        }
        prev2 = prev1;
        prev1 = curr;
    }
    let dist = usize::from(prev1[n]);
    (dist <= max_dist).then_some(dist)
}

struct VocabEntry {
    term: String,
    chars: [char; MAX_CAND_LEN],
    len: u8,
    sig: u128,
    doc_freq: u64,
}

impl VocabEntry {
    fn from_term(term: String, doc_freq: u64) -> Option<Self> {
        let mut chars = ['\0'; MAX_CAND_LEN];
        let mut len = 0usize;
        for ch in term.chars() {
            if !ch.is_alphabetic() || len >= MAX_CAND_LEN {
                return None;
            }
            chars[len] = ch;
            len += 1;
        }
        if len < MIN_TERM_LEN - 1 {
            return None;
        }
        let sig = multiset_sig(&chars[..len]);
        Some(Self {
            term,
            chars,
            len: len as u8,
            sig,
            doc_freq,
        })
    }

    #[inline]
    fn as_chars(&self) -> &[char] {
        &self.chars[..usize::from(self.len)]
    }
}

struct MissingTerm {
    index: usize,
    chars: Vec<char>,
    first: char,
    sig: u128,
    max_dist: usize,
}

/// Attempts bounded lexical typo expansion for a query whose exact FTS5 search
/// returned zero hits. Returns `Ok(None)` if no term can be safely expanded (or
/// if an `AND` query has a missing non-expandable term).
pub(in crate::journal) fn expand_fts_query(
    db: &Connection,
    workspace: &str,
    query: &str,
    join: &str,
) -> Result<Option<Zeroizing<String>>, String> {
    let raw_terms: Vec<&str> = query
        .split_whitespace()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .collect();
    if raw_terms.is_empty() {
        return Ok(None);
    }
    let require_all = join == " AND ";
    let mut missing = Vec::new();
    let mut ranges: BTreeMap<char, (usize, usize)> = BTreeMap::new();

    for (idx, &term) in raw_terms.iter().enumerate() {
        let prefix = !require_all || idx + 1 == raw_terms.len();
        let probe = quote_fts_token(term, prefix);
        if term_exists_in_fts(db, workspace, &probe)? {
            continue;
        }
        let Some(candidate) = parse_expandable_term(idx, term) else {
            if require_all {
                return Ok(None);
            }
            continue;
        };
        let min_len = candidate.chars.len().saturating_sub(candidate.max_dist);
        let max_len = (candidate.chars.len() + candidate.max_dist).min(MAX_CAND_LEN);
        ranges
            .entry(candidate.first)
            .and_modify(|(lo, hi)| {
                *lo = (*lo).min(min_len);
                *hi = (*hi).max(max_len);
            })
            .or_insert((min_len, max_len));
        missing.push(candidate);
    }

    if missing.is_empty() {
        return Ok(None);
    }

    let mut expansions: HashMap<usize, Vec<String>> = HashMap::with_capacity(missing.len());

    if let Some(mut loaded) = try_init_fts5vocab(db) {
        let mut cache: BTreeMap<char, [Vec<VocabEntry>; MAX_CAND_LEN + 1]> = BTreeMap::new();
        for item in &missing {
            let &(min_len, max_len) = &ranges[&item.first];
            if let std::collections::btree_map::Entry::Vacant(slot) = cache.entry(item.first) {
                let Some(buckets) = load_fts5vocab_letter(db, item.first, min_len, max_len) else {
                    loaded = false;
                    break;
                };
                slot.insert(buckets);
            }
            let matches = rank_candidates(&cache[&item.first], item);
            if matches.is_empty() {
                if require_all {
                    return Ok(None);
                }
                continue;
            }
            expansions.insert(item.index, matches);
        }
        if !loaded {
            expansions.clear();
            let buckets = load_vocab_fallback(db, workspace, &ranges)?;
            for item in &missing {
                let matches = rank_candidates(&buckets, item);
                if matches.is_empty() {
                    if require_all {
                        return Ok(None);
                    }
                    continue;
                }
                expansions.insert(item.index, matches);
            }
        }
    } else {
        let buckets = load_vocab_fallback(db, workspace, &ranges)?;
        for item in &missing {
            let matches = rank_candidates(&buckets, item);
            if matches.is_empty() {
                if require_all {
                    return Ok(None);
                }
                continue;
            }
            expansions.insert(item.index, matches);
        }
    }

    if expansions.is_empty() {
        return Ok(None);
    }

    let mut expr = Zeroizing::new(String::new());
    for (idx, &term) in raw_terms.iter().enumerate() {
        if !expr.is_empty() {
            expr.push_str(join);
        }
        if let Some(cands) = expansions.get(&idx) {
            expr.push('(');
            for (ci, cand) in cands.iter().enumerate() {
                if ci > 0 {
                    expr.push_str(" OR ");
                }
                expr.push_str(&quote_fts_token(cand, false));
            }
            expr.push(')');
        } else {
            let prefix = !require_all || idx + 1 == raw_terms.len();
            expr.push_str(&quote_fts_token(term, prefix));
        }
    }
    Ok(Some(expr))
}

fn parse_expandable_term(index: usize, term: &str) -> Option<MissingTerm> {
    if !term.chars().all(char::is_alphabetic) {
        return None;
    }
    let chars: Vec<char> = term.to_lowercase().chars().collect();
    let max_dist = max_edit_distance(chars.len())?;
    let first = *chars.first()?;
    let sig = multiset_sig(&chars);
    Some(MissingTerm {
        index,
        chars,
        first,
        sig,
        max_dist,
    })
}

fn rank_candidates(
    buckets: &[Vec<VocabEntry>; MAX_CAND_LEN + 1],
    item: &MissingTerm,
) -> Vec<String> {
    let q_len = item.chars.len();
    let lo = q_len.saturating_sub(item.max_dist);
    let hi = (q_len + item.max_dist).min(MAX_CAND_LEN);
    let max_u32 = item.max_dist as u32;
    let mut hits: Vec<(usize, u64, &str)> = Vec::new();

    for bucket in &buckets[lo..=hi] {
        for entry in bucket {
            if entry.chars[0] != item.first {
                continue;
            }
            if !sig_within_dist(item.sig, entry.sig, max_u32) {
                continue;
            }
            if let Some(dist) = bounded_damerau(&item.chars, entry.as_chars(), item.max_dist)
                && dist > 0
            {
                hits.push((dist, entry.doc_freq, entry.term.as_str()));
            }
        }
    }
    if hits.is_empty() {
        return Vec::new();
    }
    hits.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(b.2))
    });
    let best_dist = hits[0].0;
    hits.into_iter()
        .filter(|(dist, _, _)| *dist == best_dist)
        .take(MAX_EXPANSIONS)
        .map(|(_, _, term)| term.to_owned())
        .collect()
}

fn term_exists_in_fts(db: &Connection, workspace: &str, fts_term: &str) -> Result<bool, String> {
    Ok(db.scalar(
        "SELECT 1 FROM text_search WHERE text_search MATCH ?1 AND workspace_id=?2 LIMIT 1",
        &[Param::Text(fts_term), Param::Text(workspace)],
    )? != Cell::Null)
}

fn quote_fts_token(term: &str, prefix: bool) -> String {
    let mut out = String::with_capacity(term.len() + 3);
    out.push('"');
    for ch in term.chars() {
        out.push(ch);
        if ch == '"' {
            out.push(ch);
        }
    }
    out.push('"');
    if prefix {
        out.push('*');
    }
    out
}

/// Pre-registers `temp._ff_vocab` (`fts5vocab(main, text_search, row)`) in SQLite's
/// in-memory `temp` schema BEFORE `PRAGMA query_only=ON` is set on read-only connections.
/// Never writes to `journal.db`; silently ignores any error (e.g. absent `text_search`) so
/// the bounded fallback path remains intact.
pub(in crate::journal) fn init_fts5vocab_if_present(db: &Connection) {
    if db
        .scalar(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='text_search' LIMIT 1",
            &[],
        )
        .ok()
        .is_some_and(|cell| cell != Cell::Null)
    {
        let _ = db.execute(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp._ff_vocab USING fts5vocab(main, text_search, row)",
            &[],
        );
    }
}

/// Primary path: prepares `fts5vocab(main, text_search, row)` in `temp`.
/// Checks `sqlite_temp_master` first so read-only connections that pre-registered
/// `temp._ff_vocab` before `PRAGMA query_only=ON` (and repeated 0-hit/typo queries on
/// read-write connections) reuse it immediately without executing `CREATE` or flushing
/// the prepared-statement LRU cache. Returns `None` only when `PRAGMA query_only=ON`
/// and `_ff_vocab` was not pre-registered, triggering the bounded fallback.
fn try_init_fts5vocab(db: &Connection) -> Option<bool> {
    if db
        .scalar(
            "SELECT 1 FROM sqlite_temp_master WHERE type='table' AND name='_ff_vocab' LIMIT 1",
            &[],
        )
        .ok()
        .is_some_and(|cell| cell != Cell::Null)
    {
        return Some(true);
    }
    if db.scalar("PRAGMA query_only", &[]).ok() == Some(Cell::Integer(1)) {
        return None;
    }
    db.execute(
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp._ff_vocab USING fts5vocab(main, text_search, row)",
        &[],
    )
    .ok()
    .map(|()| true)
}

fn load_fts5vocab_letter(
    db: &Connection,
    first: char,
    min_len: usize,
    max_len: usize,
) -> Option<[Vec<VocabEntry>; MAX_CAND_LEN + 1]> {
    let mut buckets: [Vec<VocabEntry>; MAX_CAND_LEN + 1] = std::array::from_fn(|_| Vec::new());
    let mut cursor = first.to_string();
    let upper = char::from_u32(u32::from(first) + 1).map(|c| c.to_string());
    for page in 0..VOCAB_MAX_PAGES {
        let rows = Zeroizing::new(
            match (&upper, page == 0) {
                (Some(hi), true) => db.query(
                    "SELECT term, doc FROM temp._ff_vocab WHERE term>=?1 AND term<?2 AND length(term) BETWEEN ?3 AND ?4 ORDER BY term ASC LIMIT ?5",
                    &[
                        Param::Text(&cursor),
                        Param::Text(hi),
                        Param::Integer(min_len as i64),
                        Param::Integer(max_len as i64),
                        Param::Integer(VOCAB_PAGE),
                    ],
                ),
                (Some(hi), false) => db.query(
                    "SELECT term, doc FROM temp._ff_vocab WHERE term>?1 AND term<?2 AND length(term) BETWEEN ?3 AND ?4 ORDER BY term ASC LIMIT ?5",
                    &[
                        Param::Text(&cursor),
                        Param::Text(hi),
                        Param::Integer(min_len as i64),
                        Param::Integer(max_len as i64),
                        Param::Integer(VOCAB_PAGE),
                    ],
                ),
                (None, true) => db.query(
                    "SELECT term, doc FROM temp._ff_vocab WHERE term>=?1 AND length(term) BETWEEN ?2 AND ?3 ORDER BY term ASC LIMIT ?4",
                    &[
                        Param::Text(&cursor),
                        Param::Integer(min_len as i64),
                        Param::Integer(max_len as i64),
                        Param::Integer(VOCAB_PAGE),
                    ],
                ),
                (None, false) => db.query(
                    "SELECT term, doc FROM temp._ff_vocab WHERE term>?1 AND length(term) BETWEEN ?2 AND ?3 ORDER BY term ASC LIMIT ?4",
                    &[
                        Param::Text(&cursor),
                        Param::Integer(min_len as i64),
                        Param::Integer(max_len as i64),
                        Param::Integer(VOCAB_PAGE),
                    ],
                ),
            }
            .ok()?,
        );
        let count = rows.len();
        for row in rows.iter() {
            let [Cell::Text(term), Cell::Integer(doc)] = row.as_slice() else {
                continue;
            };
            cursor.clone_from(term);
            if let Some(entry) = VocabEntry::from_term(term.clone(), (*doc).max(0) as u64) {
                let len = usize::from(entry.len);
                if len >= min_len && len <= max_len {
                    buckets[len].push(entry);
                }
            }
        }
        if count < VOCAB_PAGE as usize {
            break;
        }
    }
    Some(buckets)
}

/// Read-only / no-fts5vocab fallback: bounded keyset scan of recent `text_search`
/// rows in `workspace`, tokenizing Unicode alphabetic words into length buckets
/// and scrubbing decrypted text buffers immediately via `Zeroizing`.
fn load_vocab_fallback(
    db: &Connection,
    workspace: &str,
    ranges: &BTreeMap<char, (usize, usize)>,
) -> Result<[Vec<VocabEntry>; MAX_CAND_LEN + 1], String> {
    let mut freqs: HashMap<String, u64> = HashMap::new();
    let mut seen_in_doc: BTreeSet<String> = BTreeSet::new();
    let mut cursor = i64::MAX;
    let mut scanned = 0usize;

    while scanned < FALLBACK_MAX_ROWS {
        let rows = Zeroizing::new(db.query(
            "SELECT rowid, substr(body, 1, ?3) FROM text_search WHERE workspace_id=?1 AND rowid<?2 ORDER BY rowid DESC LIMIT ?4",
            &[
                Param::Text(workspace),
                Param::Integer(cursor),
                Param::Integer(FALLBACK_BODY_PREFIX_CHARS as i64),
                Param::Integer(FALLBACK_PAGE),
            ],
        )?);
        if rows.is_empty() {
            break;
        }
        let page_len = rows.len();
        for row in rows.iter() {
            let [Cell::Integer(rowid), Cell::Text(body)] = row.as_slice() else {
                continue;
            };
            cursor = *rowid;
            seen_in_doc.clear();
            for raw_tok in body.split(|ch: char| !ch.is_alphanumeric()) {
                if raw_tok.len() < MIN_TERM_LEN - 1 || !raw_tok.chars().all(char::is_alphabetic) {
                    continue;
                }
                let lower = raw_tok.to_lowercase();
                let Some(first) = lower.chars().next() else {
                    continue;
                };
                let Some(&(min_len, max_len)) = ranges.get(&first) else {
                    continue;
                };
                let char_len = lower.chars().count();
                if char_len < min_len || char_len > max_len {
                    continue;
                }
                if seen_in_doc.insert(lower.clone()) {
                    if let Some(count) = freqs.get_mut(&lower) {
                        *count += 1;
                    } else if freqs.len() < FALLBACK_MAX_TERMS {
                        freqs.insert(lower, 1);
                    }
                }
            }
        }
        scanned += page_len;
        if page_len < FALLBACK_PAGE as usize {
            break;
        }
    }

    let mut buckets: [Vec<VocabEntry>; MAX_CAND_LEN + 1] = std::array::from_fn(|_| Vec::new());
    for (term, doc_freq) in freqs {
        if let Some(entry) = VocabEntry::from_term(term, doc_freq) {
            buckets[usize::from(entry.len)].push(entry);
        }
    }
    Ok(buckets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiset_sig_is_zero_false_negative_across_all_edit_types() {
        let pairs = [
            ("oath", "oauth", 1),
            ("refesh", "refresh", 1),
            ("stirpe", "stripe", 1),
            ("webhoook", "webhook", 1),
            ("kubctl", "kubectl", 1),
            ("rollot", "rollout", 1),
            ("sqlcypher", "sqlcipher", 1),
            ("calender", "calendar", 1),
            ("protobuff", "protobuf", 1),
            ("shema", "schema", 1),
            ("rysnc", "rsync", 1),
            ("bakup", "backup", 1),
            ("sqlcypheer", "sqlcipher", 2),
        ];
        for (q, cand, expect_dist) in pairs {
            let qc: Vec<char> = q.chars().collect();
            let cc: Vec<char> = cand.chars().collect();
            let max_d = max_edit_distance(qc.len()).unwrap();
            assert!(
                sig_within_dist(multiset_sig(&qc), multiset_sig(&cc), max_d as u32),
                "signature rejected true typo {q} -> {cand}"
            );
            assert_eq!(
                bounded_damerau(&qc, &cc, max_d),
                Some(expect_dist),
                "{q} -> {cand}"
            );
        }

        // Far terms are filtered out by the O(1) bit signature.
        let far_q: Vec<char> = "quantum".chars().collect();
        let far_c: Vec<char> = "kubectl".chars().collect();
        assert!(!sig_within_dist(
            multiset_sig(&far_q),
            multiset_sig(&far_c),
            1
        ));
    }

    #[test]
    fn bounded_damerau_respects_distance_caps_and_unicode() {
        let a: Vec<char> = "über".chars().collect();
        let b: Vec<char> = "übre".chars().collect();
        assert_eq!(bounded_damerau(&a, &b, 1), Some(1));
        assert_eq!(max_edit_distance(3), None);
        assert_eq!(max_edit_distance(4), Some(1));
        assert_eq!(max_edit_distance(7), Some(1));
        assert_eq!(max_edit_distance(8), Some(2));
        assert_eq!(max_edit_distance(24), Some(2));
        assert_eq!(max_edit_distance(25), None);
    }

    #[test]
    fn rank_candidates_prefers_closest_distance_then_doc_frequency_and_caps_at_three() {
        let mut buckets: [Vec<VocabEntry>; MAX_CAND_LEN + 1] = std::array::from_fn(|_| Vec::new());
        for (word, freq) in [
            ("webhook", 5),
            ("webhooks", 50), // dist 2 from "webhoook" -> excluded because dist 1 exists
            ("webhoox", 1),   // dist 2
        ] {
            let entry = VocabEntry::from_term(word.into(), freq).unwrap();
            buckets[usize::from(entry.len)].push(entry);
        }
        let item = parse_expandable_term(0, "webhoook").unwrap();
        assert_eq!(rank_candidates(&buckets, &item), vec!["webhook"]);

        // Four dist-1 matches -> top 3 by doc_freq descending.
        let mut buckets2: [Vec<VocabEntry>; MAX_CAND_LEN + 1] = std::array::from_fn(|_| Vec::new());
        for (word, freq) in [("tokea", 2), ("tokeb", 9), ("tokec", 5), ("toked", 1)] {
            let entry = VocabEntry::from_term(word.into(), freq).unwrap();
            buckets2[usize::from(entry.len)].push(entry);
        }
        let item2 = parse_expandable_term(0, "token").unwrap();
        assert_eq!(
            rank_candidates(&buckets2, &item2),
            vec!["tokeb", "tokec", "tokea"]
        );
    }

    #[test]
    fn typo_expansion_uses_fts5vocab_on_rw_readonly_snapshot_and_persistent_and_matches_fallback() {
        use crate::clock::{ManualClock, WallClock};
        use crate::engine::{Ask, Engine, Paths, Reader, Reads, Selector};
        use crate::ids::{Feeder, WorkspaceId};
        use crate::journal::{Filter, Journal, Snapshot};
        use crate::storage::VerifiedCipher;
        use std::rc::Rc;
        use std::time::Duration;

        let dir = std::env::temp_dir().join(format!(
            "fatfish-typo-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&dir)
            .unwrap();
        let paths = Paths::under(&dir).unwrap();
        let now_ns = crate::journal::schema::wall_ns("2026-10-15T12:00:00Z").unwrap() as u64;
        let clock: Rc<dyn WallClock> = Rc::new(ManualClock::new(now_ns));
        Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();
        let mut engine = Engine::open(&paths, clock.clone(), Duration::ZERO).unwrap();
        engine.set_source(Feeder::Note, Ask::Enable).unwrap();
        let batch = concat!(
            r#"{"v":1,"feeder":"note","text":"Verify stripe webhook signature and sqlcipher amalgamation","ref":"r-stripe"}"#,
            "\n",
            r#"{"v":1,"feeder":"note","text":"Rotate oauth token refresh path before deploy","ref":"r-oauth"}"#,
            "\n",
        );
        engine.ingest(batch.as_bytes()).unwrap();
        let ws = WorkspaceId::parse("agents").unwrap();

        // Read-write connection uses fts5vocab directly; repeated calls reuse temp._ff_vocab.
        assert!(try_init_fts5vocab(engine.journal().db()).is_some());
        assert!(try_init_fts5vocab(engine.journal().db()).is_some());
        let rw_hits = engine
            .journal()
            .search_filtered(&ws, "stirpe webhoook signature", &Filter::default(), 10)
            .unwrap();
        assert_eq!(rw_hits.len(), 1);
        assert_eq!(rw_hits[0].envelope["item"]["ref"], "r-stripe");
        let rw_hits2 = engine
            .journal()
            .search_filtered(&ws, "oath token refesh", &Filter::default(), 10)
            .unwrap();
        assert_eq!(rw_hits2.len(), 1);
        assert_eq!(rw_hits2[0].envelope["item"]["ref"], "r-oauth");
        assert!(
            engine
                .journal()
                .search_filtered(&ws, "quantum annealing proofs", &Filter::default(), 10)
                .unwrap()
                .is_empty()
        );
        let rw_exp_stripe = expand_fts_query(
            engine.journal().db(),
            ws.as_str(),
            "sqlcypher amalgamation",
            " AND ",
        )
        .unwrap();
        let rw_exp_oauth = expand_fts_query(
            engine.journal().db(),
            ws.as_str(),
            "oath token refesh",
            " AND ",
        )
        .unwrap();
        drop(engine);

        // 1. Read-only Reader (`open_read_with_views` -> `Snapshot`) pre-registers temp._ff_vocab
        // before PRAGMA query_only=ON so it takes the fast fts5vocab path while staying read-only.
        let reader = Reader::open(&paths, clock.clone(), Duration::ZERO).unwrap();
        assert_eq!(
            reader
                .journal()
                .db()
                .scalar("PRAGMA query_only", &[])
                .unwrap(),
            Cell::Integer(1)
        );
        assert!(
            reader
                .journal()
                .db()
                .execute("DELETE FROM observations", &[])
                .is_err(),
            "read-only reader must still refuse writes"
        );
        assert!(
            try_init_fts5vocab(reader.journal().db()).is_some(),
            "read-only Reader must use pre-registered temp._ff_vocab"
        );
        assert_eq!(
            expand_fts_query(
                reader.journal().db(),
                ws.as_str(),
                "sqlcypher amalgamation",
                " AND "
            )
            .unwrap(),
            rw_exp_stripe
        );
        assert_eq!(
            expand_fts_query(
                reader.journal().db(),
                ws.as_str(),
                "oath token refesh",
                " AND "
            )
            .unwrap(),
            rw_exp_oauth
        );
        let ro_hits = reader
            .journal()
            .search_filtered(&ws, "sqlcypher amalgamation", &Filter::default(), 10)
            .unwrap();
        assert_eq!(ro_hits.len(), 1);
        assert_eq!(ro_hits[0].envelope["item"]["ref"], "r-stripe");
        let ro_hits2 = reader
            .journal()
            .search_filtered(&ws, "oath token refesh", &Filter::default(), 10)
            .unwrap();
        assert_eq!(ro_hits2.len(), 1);
        assert_eq!(ro_hits2[0].envelope["item"]["ref"], "r-oauth");
        let (ctx_hits, _) = reader
            .journal()
            .context(&ws, Some("sqlcypher"), &Filter::default())
            .unwrap();
        assert_eq!(ctx_hits.len(), 1);
        assert_eq!(ctx_hits[0].envelope["item"]["ref"], "r-stripe");
        assert!(
            reader
                .journal()
                .search_filtered(&ws, "violin bow rehair appointment", &Filter::default(), 10)
                .unwrap()
                .is_empty()
        );
        drop(reader);

        // 2. Direct `Snapshot::open` also pre-registers temp._ff_vocab before PRAGMA query_only=ON.
        let key = crate::engine::read_key_bytes(&paths).unwrap();
        let snap = Snapshot::open(&paths.journal, key.as_ref(), Box::new(clock.clone())).unwrap();
        assert_eq!(
            snap.db().scalar("PRAGMA query_only", &[]).unwrap(),
            Cell::Integer(1)
        );
        assert!(
            try_init_fts5vocab(snap.db()).is_some(),
            "Snapshot::open must pre-register temp._ff_vocab"
        );
        assert_eq!(
            expand_fts_query(snap.db(), ws.as_str(), "sqlcypher amalgamation", " AND ").unwrap(),
            rw_exp_stripe
        );
        drop(snap);

        // 3. Persistent read-only Journal (`open_persistent_read_with_views`, used by `fatfish rpc`)
        // uses temp._ff_vocab AND survives an external `forget --all` (which drops/recreates text_search).
        let (persistent, guard, mut dv, mut sv) = Journal::open_persistent_read_with_views(
            &paths.journal,
            key.as_ref(),
            Box::new(clock.clone()),
            None,
        )
        .unwrap();
        assert_eq!(
            persistent.db().scalar("PRAGMA query_only", &[]).unwrap(),
            Cell::Integer(1)
        );
        assert!(
            try_init_fts5vocab(persistent.db()).is_some(),
            "persistent read-only Journal must use pre-registered temp._ff_vocab"
        );
        assert_eq!(
            expand_fts_query(
                persistent.db(),
                ws.as_str(),
                "sqlcypher amalgamation",
                " AND "
            )
            .unwrap(),
            rw_exp_stripe
        );
        let p_hits = persistent
            .search_filtered(&ws, "stirpe webhoook signature", &Filter::default(), 10)
            .unwrap();
        assert_eq!(p_hits.len(), 1);
        assert_eq!(p_hits[0].envelope["item"]["ref"], "r-stripe");
        // Drop shared lock so an external writer can run `forget --all` + re-ingest.
        drop(guard);

        // 4. Raw read-only Connection without pre-registered temp._ff_vocab still exercises
        // `load_vocab_fallback` and produces identical typo expansions.
        let cipher = VerifiedCipher::linked().unwrap();
        let raw_ro = cipher
            .open(&paths.journal.join("journal.db"), key.as_ref(), true)
            .unwrap();
        assert!(
            try_init_fts5vocab(&raw_ro).is_none(),
            "raw query_only connection without pre-init must exercise fallback path"
        );
        assert_eq!(
            expand_fts_query(&raw_ro, ws.as_str(), "sqlcypher amalgamation", " AND ").unwrap(),
            rw_exp_stripe,
            "fallback expansion must match fts5vocab expansion"
        );
        assert_eq!(
            expand_fts_query(&raw_ro, ws.as_str(), "oath token refesh", " AND ").unwrap(),
            rw_exp_oauth,
            "fallback expansion must match fts5vocab expansion"
        );
        drop(raw_ro);

        // Verify persistent reader survives external `forget --all` (rebuilding text_search) + new ingest.
        let mut writer = Engine::open(&paths, clock.clone(), Duration::ZERO).unwrap();
        writer.forget(&Selector::All).unwrap();
        writer
            .ingest(
                br#"{"v":1,"feeder":"note","text":"Rebuilt postgresql replication slot check","ref":"r-pg"}"#,
            )
            .unwrap();
        drop(writer);
        let _guard2 = persistent.lock_shared().unwrap();
        assert!(persistent.sync_external_changes(&mut dv, &mut sv).unwrap());
        let after_rebuild = persistent
            .search_filtered(&ws, "postgrsql replication", &Filter::default(), 10)
            .unwrap();
        assert_eq!(after_rebuild.len(), 1);
        assert_eq!(after_rebuild[0].envelope["item"]["ref"], "r-pg");
        drop(_guard2);
        drop(persistent);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
