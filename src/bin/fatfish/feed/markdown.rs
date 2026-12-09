//! `fatfish feed-markdown`: local Markdown folder collector.
//!
//! Reuses `Feeder::Note` and `notes` consent (`source_hold(Feeder::Note)`),
//! splits files at `#` / `##` / `###` headings under 32 KiB per section, stamps
//! at ingest time (`captured = None`), and emits `md:<path_tag>#<section_slug>`
//! with `-2`, `-3` content revision suffixes so `context.rs` automatically drops
//! superseded revisions while unchanged sections emit zero duplicates.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Error, Line, NoteRevision, Reader, Reads, Status};
use fatfish::ids::Feeder;
use serde_json::json;
use zeroize::Zeroizing;

use super::cache::{CacheEntry, CacheKey, SLOT_MARKDOWN, StatCache};
use super::jsonl::{DirListingCache, FileStat, list_dir, lstat_regular};
use super::{FeedGate, MAX_TEXT, ParseCounts, clean, cut, path_tag_hex, push_line};
use crate::{Cli, Fail, Ordered, emit, say};

/// Maximum single Markdown file size read into memory (16 MiB).
const MAX_MARKDOWN_BYTES: u64 = 16 * 1024 * 1024;
const SKIP_DIRS: &[&str] = &["node_modules", "target"];

/// Walks `*.md` under `root`, refusing all symlinks via `lstat`, and skipping
/// hidden directories (including `.git`), `node_modules`, and `target`.
pub(super) fn discover_files(
    root: &Path,
    mut dir_cache: Option<&mut DirListingCache>,
    sweep_start: SystemTime,
    use_dir_cache: bool,
) -> Vec<(PathBuf, FileStat, String)> {
    let locator = root
        .file_name()
        .and_then(|n| n.to_str())
        .map(clean)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "markdown".to_owned());
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Some(entries) = list_dir(&dir, dir_cache.as_deref_mut(), sweep_start, use_dir_cache)
        else {
            continue;
        };
        for entry in entries.iter() {
            let name = entry.name.to_string_lossy();
            let path = dir.join(&entry.name);
            if entry.is_dir {
                if name.starts_with('.') || SKIP_DIRS.contains(&name.as_ref()) {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if !entry.is_file {
                continue;
            }
            if !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            {
                continue;
            }
            let Some(stat) = lstat_regular(&path) else {
                continue;
            };
            files.push((path, stat, locator.clone()));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn read_markdown_file(path: &Path) -> Result<(Zeroizing<String>, FileStat), &'static str> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "read_failed")?;
    let meta = file.metadata().map_err(|_| "read_failed")?;
    if !meta.file_type().is_file() {
        return Err("read_failed");
    }
    if meta.len() > MAX_MARKDOWN_BYTES {
        return Err("too_large");
    }
    let stat = FileStat::from_meta(&meta);
    let mut raw = Zeroizing::new(Vec::new());
    file.take(MAX_MARKDOWN_BYTES.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|_| "read_failed")?;
    if raw.len() as u64 > MAX_MARKDOWN_BYTES {
        return Err("too_large");
    }
    let text = Zeroizing::new(String::from_utf8_lossy(&raw).into_owned());
    Ok((text, stat))
}

fn parse_atx_heading(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=3).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    Some(title)
}

fn slugify(title: &str, fallback_index: usize) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        return format!("section_{fallback_index}");
    }
    // Cap slug length to leave generous room for `md:<16hex>#`, `_pN`, and `-rev` under 200 bytes.
    let trimmed = cut(&slug, 120).trim_end_matches('-');
    // Never let a base slug end in `-<digits>`, which `context::split_revision` and
    // `resolve_note_revision` reserve for content revisions (`-2`, `-3`, ...).
    if let Some((head, tail)) = trimmed.rsplit_once('-')
        && !head.is_empty()
        && !tail.is_empty()
        && tail.bytes().all(|b| b.is_ascii_digit())
    {
        return format!("{head}_{tail}");
    }
    trimmed.to_owned()
}

/// Splits `markdown` at `#`, `##`, `###` headings outside fenced code blocks and
/// ensures every returned section stays strictly under `MAX_TEXT` (32 KiB).
pub(super) fn split_sections(markdown: &str) -> Vec<(String, String)> {
    let mut raw_sections: Vec<(String, String)> = Vec::new();
    let mut current_title: Option<String> = None;
    let mut current_body = String::new();
    let mut in_fence: Option<(u8, usize)> = None;
    let mut heading_idx = 0usize;

    let flush = |title: Option<String>,
                 body: &mut String,
                 out: &mut Vec<(String, String)>,
                 idx: &mut usize| {
        let cleaned = clean(body.trim());
        body.clear();
        if cleaned.is_empty() {
            return;
        }
        let slug = match title {
            Some(t) => {
                *idx += 1;
                slugify(&t, *idx)
            }
            None => "intro".to_owned(),
        };
        out.push((slug, cleaned));
    };

    for raw_line in markdown.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim_start();
        if let Some((fence_ch, fence_len)) = in_fence {
            let run = trimmed.bytes().take_while(|&b| b == fence_ch).count();
            if run >= fence_len && trimmed[run..].trim().is_empty() {
                in_fence = None;
            }
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let ch = trimmed.as_bytes()[0];
            let run = trimmed.bytes().take_while(|&b| b == ch).count();
            in_fence = Some((ch, run));
        } else if let Some(title) = parse_atx_heading(line) {
            flush(
                current_title.take(),
                &mut current_body,
                &mut raw_sections,
                &mut heading_idx,
            );
            current_title = Some(title.to_owned());
        }
        if !current_body.is_empty() {
            current_body.push('\n');
        }
        current_body.push_str(line);
    }
    flush(
        current_title.take(),
        &mut current_body,
        &mut raw_sections,
        &mut heading_idx,
    );

    // Deduplicate identical slugs inside a file using `_2`, `_3` (underscore, never `-2`
    // which is reserved for content revisions), and split oversized sections <= 32 KiB.
    let mut seen_slugs: HashMap<String, usize> = HashMap::new();
    let mut final_sections = Vec::with_capacity(raw_sections.len());
    for (base_slug, text) in raw_sections {
        let count = seen_slugs.entry(base_slug.clone()).or_insert(0);
        *count += 1;
        let unique_slug = if *count == 1 {
            base_slug
        } else {
            format!("{base_slug}_{}", *count)
        };
        if text.len() <= MAX_TEXT {
            final_sections.push((unique_slug, text));
        } else {
            for (part_idx, chunk) in split_oversized(&text, MAX_TEXT).into_iter().enumerate() {
                let part_slug = if part_idx == 0 {
                    unique_slug.clone()
                } else {
                    format!("{unique_slug}_p{}", part_idx + 1)
                };
                final_sections.push((part_slug, chunk));
            }
        }
    }
    final_sections
}

fn split_oversized(text: &str, max_bytes: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if rest.len() <= max_bytes {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                chunks.push(trimmed.to_owned());
            }
            break;
        }
        let mut split_at = cut(rest, max_bytes).len();
        if let Some(nl) = rest[..split_at].rfind('\n')
            && nl >= max_bytes / 4
        {
            split_at = nl + 1;
        }
        if split_at == 0 {
            split_at = rest.chars().next().map_or(rest.len(), char::len_utf8);
        }
        let head = rest[..split_at].trim();
        if !head.is_empty() {
            chunks.push(head.to_owned());
        }
        rest = rest[split_at..].trim_start_matches('\n');
    }
    chunks
}

pub(super) struct MarkdownSection {
    pub base_ref: String,
    pub text: Zeroizing<String>,
}

pub(super) struct ParsedMarkdownFile {
    pub sections: Vec<MarkdownSection>,
    pub stat: FileStat,
}

/// Reads and splits one Markdown file into `md:<path_tag>#<section_slug>` sections.
pub(super) fn parse_file(path: &Path) -> Result<ParsedMarkdownFile, &'static str> {
    let (content, stat) = read_markdown_file(path)?;
    let tag = path_tag_hex(path);
    let sections = split_sections(&content)
        .into_iter()
        .map(|(slug, text)| MarkdownSection {
            base_ref: format!("md:{tag}#{slug}"),
            text: Zeroizing::new(text),
        })
        .collect();
    Ok(ParsedMarkdownFile { sections, stat })
}

#[derive(Default)]
pub(super) struct ResolvedMarkdown {
    pub lines: Vec<Line>,
    pub unchanged_ids: Vec<String>,
    pub tombstoned: usize,
    pub counts: ParseCounts,
}

/// Resolves parsed Markdown sections against `reads` (read-only): skips secrets,
/// counts unchanged revisions as duplicates without triggering writes, respects
/// active 30-day tombstones, and emits `-2`/`-3` revisions when a section changed.
pub(super) fn resolve_sections<R: Reads + ?Sized>(
    reads: &R,
    sections: Vec<MarkdownSection>,
    locator: &str,
) -> Result<ResolvedMarkdown, Error> {
    let mut out = ResolvedMarkdown::default();
    let locator_opt = (!locator.is_empty()).then_some(locator);
    for section in sections {
        // Gate secrets before probing/bumping revisions so secret text never probes revisions.
        if fatfish::engine::looks_secret(&section.text) {
            out.counts.secrets += 1;
            continue;
        }
        match reads.resolve_note_revision(&section.base_ref, &section.text)? {
            NoteRevision::Unchanged { observation_id, .. } => {
                out.unchanged_ids.push(observation_id);
            }
            NoteRevision::Tombstoned(_) => {
                out.tombstoned += 1;
            }
            NoteRevision::New(rev_ref) => {
                push_line(
                    &mut out.lines,
                    &mut out.counts,
                    Line::new(Feeder::Note, section.text, Some(&rev_ref), locator_opt),
                );
            }
        }
    }
    Ok(out)
}

pub(super) fn build_cache_entry(key: &CacheKey, path_tag: [u8; 16], stat: &FileStat) -> CacheEntry {
    CacheEntry {
        path_tag,
        stat_tag: key.stat_tag(stat),
        offset: 0,
        counter: 0,
        flags: 0,
        tail_tag: [0u8; 8],
    }
}

impl Cli {
    pub(crate) fn feed_markdown(&self, wait: Duration) -> Result<u8, Fail> {
        let list = self.args.has("--list");
        let watch = self.args.has("--watch");
        let unwatch = self.args.has("--unwatch");
        let no_cache = self.args.has("--no-cache");

        if list && (watch || unwatch || no_cache || !self.args.words.is_empty()) {
            return Err(Fail::Usage(
                "feed-markdown --list takes no folder or other options. See fatfish feed-markdown --help"
                    .into(),
            ));
        }
        if watch && unwatch {
            return Err(Fail::Usage(
                "feed-markdown takes either --watch or --unwatch, not both".into(),
            ));
        }

        let paths = self.paths.as_ref().expect("feed paths");
        if list {
            let reader = Reader::open(paths, Rc::new(MonotonicClock::default()), wait)?;
            let roots = reader.feed_roots()?;
            if self.json {
                emit(Ordered(&[
                    ("v", json!(1)),
                    ("ok", json!(true)),
                    ("roots", json!(roots)),
                ]))?;
            } else if roots.is_empty() {
                say("No watched markdown folders.")?;
            } else {
                for root in &roots {
                    say(root)?;
                }
            }
            return Ok(0);
        }

        let [dir_arg] = self.args.words.as_slice() else {
            return Err(Fail::Usage(
                "feed-markdown needs a folder or --list. See fatfish feed-markdown --help".into(),
            ));
        };

        if unwatch {
            let target = fs::canonicalize(dir_arg)
                .or_else(|_| std::path::absolute(dir_arg))
                .map_err(|_| Fail::Usage("feed-markdown folder path is invalid".into()))?;
            let target_s = target
                .to_str()
                .ok_or_else(|| Fail::Usage("feed-markdown folder path must be UTF-8".into()))?
                .to_owned();
            let mut engine = Engine::open(paths, Rc::new(MonotonicClock::default()), wait)?;
            let mut roots = engine.feed_roots()?;
            let before = roots.len();
            roots.retain(|r| r != &target_s);
            let changed = roots.len() != before && engine.set_feed_roots(&roots)?;
            if self.json {
                emit(Ordered(&[
                    ("v", json!(1)),
                    ("ok", json!(true)),
                    ("root", json!(target_s)),
                    ("watched", json!(false)),
                    ("changed", json!(changed)),
                ]))?;
            } else if changed {
                say(&format!("Unwatched {target_s}"))?;
            } else {
                say(&format!("Not watching {target_s}"))?;
            }
            return Ok(0);
        }

        // Consent check via read-only Reader BEFORE touching disk or writing feed_roots.
        let mut token = match self.open_admitted_feed(Feeder::Note, wait)? {
            FeedGate::Ready(token) => token,
            FeedGate::Done(code) => return Ok(code),
        };

        let meta = match fs::symlink_metadata(dir_arg) {
            Ok(m) if !m.file_type().is_symlink() => m,
            Ok(_) => {
                eprintln!("feed-markdown: refusing symlink folder {dir_arg}");
                return Ok(1);
            }
            Err(_) => {
                eprintln!("feed-markdown: folder not found: {dir_arg}");
                return Ok(1);
            }
        };
        if !meta.is_dir() {
            eprintln!("feed-markdown: not a folder: {dir_arg}");
            return Ok(1);
        }
        let canonical = fs::canonicalize(dir_arg).map_err(|_| Error::of("internal"))?;
        let canonical_s = canonical
            .to_str()
            .ok_or_else(|| Fail::Usage("feed-markdown folder path must be UTF-8".into()))?
            .to_owned();

        if watch {
            let mut engine = Engine::open(paths, Rc::new(MonotonicClock::default()), wait)?;
            let mut roots = engine.feed_roots()?;
            if !roots.contains(&canonical_s) {
                roots.push(canonical_s);
                engine.set_feed_roots(&roots)?;
            }
            token = engine.sync_token()?;
        }

        let cache_key = (!no_cache).then(|| CacheKey::derive(paths).ok()).flatten();
        let mut cache = cache_key
            .as_ref()
            .map(|k| StatCache::load(paths, k, &token).0);

        let sweep_start = SystemTime::now();
        let discovered = discover_files(&canonical, None, sweep_start, false);

        let mut dirty_parsed = Vec::new();
        for (path, stat, locator) in discovered {
            let path_tag = cache_key.as_ref().map(|k| k.path_tag(SLOT_MARKDOWN, &path));
            let stat_tag = cache_key.as_ref().map(|k| k.stat_tag(&stat));
            if let (Some(c), Some(pt), Some(st)) = (cache.as_ref(), path_tag, stat_tag)
                && c.is_clean(&pt, &st, &stat, sweep_start)
            {
                continue;
            }
            let Ok(parsed) = parse_file(&path) else {
                continue;
            };
            let entry = cache_key
                .as_ref()
                .zip(path_tag)
                .map(|(k, pt)| build_cache_entry(k, pt, &parsed.stat));
            dirty_parsed.push((parsed.sections, locator, entry));
        }

        if dirty_parsed.is_empty() {
            return self.report(&[]);
        }

        // Resolve sections against a read-only Reader so unchanged/tombstoned files never open Engine.
        let mut lines = Vec::new();
        let mut unchanged_statuses = Vec::new();
        let mut counts = ParseCounts::default();
        let mut updates = Vec::new();
        {
            let reader = Reader::open(paths, Rc::new(MonotonicClock::default()), wait)?;
            for (sections, locator, entry) in dirty_parsed {
                let resolved = resolve_sections(&reader, sections, &locator)?;
                for obs_id in resolved.unchanged_ids {
                    unchanged_statuses.push(Status::Dup(Some(obs_id)));
                }
                lines.extend(resolved.lines);
                counts.add(resolved.counts);
                if let Some(e) = entry {
                    updates.push(e);
                }
            }
        }

        if lines.is_empty() {
            counts.report("section");
            if let (Some(c), Some(k)) = (cache.as_mut(), cache_key.as_ref())
                && !updates.is_empty()
            {
                for entry in updates {
                    c.upsert(entry);
                }
                let _ = c.save(paths, k, &token);
            }
            return self.report(&unchanged_statuses);
        }

        let mut all_statuses = unchanged_statuses;
        let (ingested, post_token) = self.ingest_feed_chunks(lines, counts, "section", wait)?;
        let had_write_failed = ingested
            .iter()
            .any(|s| matches!(s, Status::Rejected(r) if r.code == "write_failed"));
        all_statuses.extend(ingested);
        if !had_write_failed
            && let (Some(c), Some(k)) = (cache.as_mut(), cache_key.as_ref())
            && !updates.is_empty()
        {
            for entry in updates {
                c.upsert(entry);
            }
            let _ = c.save(paths, k, &post_token);
        }
        self.report(&all_statuses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_headings_preserves_fenced_code_and_bounds_32k_sections() {
        let md = concat!(
            "Preamble line.\n\n",
            "# Architecture\n",
            "Main notes.\n",
            "```bash\n",
            "# not a heading inside code fence\n",
            "echo hi\n",
            "```\n",
            "## Auth Token\n",
            "Refresh details.\n",
            "### Deep Detail\n",
            "More details.\n",
            "## Auth Token\n",
            "Second occurrence.\n",
        );
        let sections = split_sections(md);
        let slugs: Vec<&str> = sections.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(
            slugs,
            [
                "intro",
                "architecture",
                "auth-token",
                "deep-detail",
                "auth-token_2"
            ]
        );
        assert!(sections[1].1.contains("# not a heading inside code fence"));

        // Oversized > 32 KiB section splits cleanly into <= 32 KiB chunks using `_p2`, `_p3`.
        let big_line = "alpha beta gamma delta epsilon zeta eta theta iota kappa\n";
        let big_body = big_line.repeat(1200); // ~68 KiB
        let big_md = format!("# Huge Section\n{big_body}");
        let big_sections = split_sections(&big_md);
        assert!(big_sections.len() >= 3);
        assert_eq!(big_sections[0].0, "huge-section");
        assert_eq!(big_sections[1].0, "huge-section_p2");
        for (_, text) in &big_sections {
            assert!(
                text.len() <= MAX_TEXT,
                "chunk exceeded 32 KiB: {}",
                text.len()
            );
        }
    }

    #[test]
    fn discover_skips_hidden_node_modules_target_and_symlinks() {
        let root = std::env::temp_dir().join(format!("fatfish-md-walk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join("target/doc")).unwrap();

        fs::write(root.join("README.md"), "# Top\n").unwrap();
        fs::write(root.join("docs/design.md"), "# Design\n").unwrap();
        fs::write(root.join("docs/ignore.txt"), "not md").unwrap();
        fs::write(root.join(".git/NOTES.md"), "# git\n").unwrap();
        fs::write(root.join(".hidden/secret.md"), "# hidden\n").unwrap();
        fs::write(root.join("node_modules/pkg/README.md"), "# nm\n").unwrap();
        fs::write(root.join("target/doc/out.md"), "# target\n").unwrap();

        let outside = std::env::temp_dir().join(format!("fatfish-md-out-{}", std::process::id()));
        let _ = fs::remove_dir_all(&outside);
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("leak.md"), "# leak\n").unwrap();
        std::os::unix::fs::symlink(outside.join("leak.md"), root.join("docs/link.md")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked-dir")).unwrap();

        let found = discover_files(&root, None, SystemTime::now(), false);
        let names: Vec<String> = found
            .iter()
            .map(|(p, _, _)| {
                p.strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, ["README.md", "docs/design.md"]);

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn numbered_headings_never_collide_with_revision_suffixes() {
        let md = "## Phase\nFirst phase body\n\n## Phase 2\nSecond phase body\n\n## Step 1 2\nNested numbers\n";
        let sections = split_sections(md);
        let slugs: Vec<&str> = sections.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(slugs, ["phase", "phase_2", "step-1_2"]);
        for slug in slugs {
            let ends_dash_digits = slug
                .rsplit_once('-')
                .is_some_and(|(_, t)| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()));
            assert!(
                !ends_dash_digits,
                "slug {slug:?} must never end in -<digits>"
            );
        }
    }
}
