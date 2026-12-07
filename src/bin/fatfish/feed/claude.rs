//! `fatfish feed-transcripts`: Claude Code transcript feeder.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fatfish::engine::looks_secret;
use fatfish::ids::Feeder;
use serde_json::{Value, json};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use super::{DAYS, FeedGate, MAX_TEXT, clean, cut, home, rfc3339};
use crate::{Cli, Fail};

/// The prompt a person typed, from one Claude Code transcript line. Tool
/// results, subagent turns, slash-command echoes and compact summaries are
/// not prompts.
fn prompt(entry: &Value) -> Option<String> {
    let flag = |key| entry.get(key).and_then(Value::as_bool).unwrap_or(false);
    if entry.get("type")?.as_str()? != "user"
        || flag("isSidechain")
        || flag("isMeta")
        || flag("isCompactSummary")
        || entry.get("toolUseResult").is_some()
    {
        return None;
    }
    let content = entry.get("message")?.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            if blocks
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) != Some("text"))
            {
                return None;
            }
            let texts: Vec<&str> = blocks
                .iter()
                .filter_map(|b| b.get("text")?.as_str())
                .collect();
            texts.join("\n")
        }
        _ => return None,
    };
    let text = text.trim();
    if text.is_empty() || text.starts_with('<') || text.starts_with("[Request interrupted") {
        return None;
    }
    Some(clean(cut(text, MAX_TEXT)))
}

/// Ingest lines for one transcript file, and how many prompts were skipped as
/// likely secrets. `fallback` names the project when a line has no `cwd`.
fn transcript_lines(bytes: &[u8], fallback: &str, now: OffsetDateTime) -> (Vec<String>, usize) {
    let since = now - time::Duration::days(DAYS);
    let (mut lines, mut secret) = (Vec::new(), 0);
    for raw in bytes.split(|b| *b == b'\n') {
        let Ok(entry) = serde_json::from_slice::<Value>(raw) else {
            continue;
        };
        let Some(text) = prompt(&entry) else {
            continue;
        };
        let Some(uuid) = entry.get("uuid").and_then(Value::as_str) else {
            continue;
        };
        let Some(at) = entry
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
        else {
            continue;
        };
        if at <= since || at > now {
            continue;
        }
        if looks_secret(&text) {
            secret += 1;
            continue;
        }
        let locator = entry
            .get("cwd")
            .and_then(Value::as_str)
            .and_then(|cwd| Path::new(cwd).file_name()?.to_str())
            .map(clean)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| fallback.to_owned());
        lines.push(
            json!({"v": 1, "feeder": "transcript", "text": text, "ref": cut(uuid, 200),
                "locator": locator, "captured": rfc3339(at.to_offset(UtcOffset::UTC))})
            .to_string(),
        );
    }
    (lines, secret)
}

/// `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`.
fn transcripts_dir() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir).join("projects")),
        None => Some(home()?.join(".claude").join("projects")),
    }
}

/// `*.jsonl` one level under each project folder, changed in the last 30 days.
/// Subagent transcripts sit deeper and are left out.
fn transcript_files(root: &Path) -> Vec<(PathBuf, String)> {
    let since = SystemTime::now() - Duration::from_secs(DAYS as u64 * 86_400);
    let mut files = Vec::new();
    let Ok(projects) = fs::read_dir(root) else {
        return files;
    };
    for project in projects.flatten() {
        let Ok(ft) = project.file_type() else {
            continue;
        };
        // Do not follow project-dir symlinks (cycle / escape).
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let name = clean(&project.file_name().to_string_lossy());
        let Ok(entries) = fs::read_dir(project.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            let path = entry.path();
            let recent = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|at| at >= since);
            if recent && path.extension().is_some_and(|e| e == "jsonl") {
                files.push((path, name.clone()));
            }
        }
    }
    files.sort();
    files
}

impl Cli {
    pub(crate) fn feed_transcripts(&self, wait: Duration) -> Result<u8, Fail> {
        match self.args.words.as_slice() {
            [] | [_] => {}
            _ => {
                return Err(Fail::Usage(
                    "feed-transcripts takes at most one folder. See fatfish feed-transcripts --help"
                        .into(),
                ));
            }
        };
        let mut engine = match self.open_admitted_feed(Feeder::Transcript, wait)? {
            FeedGate::Ready(engine) => engine,
            FeedGate::Done(code) => return Ok(code),
        };
        let root = match self.args.words.as_slice() {
            [] => transcripts_dir(),
            [dir] => Some(PathBuf::from(dir)),
            _ => unreachable!(),
        };
        let Some(root) = root.filter(|root| root.is_dir()) else {
            eprintln!(
                "No Claude Code transcripts found. Pass the folder, for example ~/.claude/projects"
            );
            return Ok(1);
        };
        let now = OffsetDateTime::now_utc();
        let (mut lines, mut secret) = (Vec::new(), 0);
        for (file, project) in transcript_files(&root) {
            let Ok(bytes) = fs::read(&file) else {
                continue;
            };
            let (more, skipped) = transcript_lines(&bytes, &project, now);
            lines.extend(more);
            secret += skipped;
        }
        self.feed_into(&mut engine, &lines, secret, "prompt")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::test_support::{now, texts};

    #[test]
    fn keeps_typed_prompts_only() {
        let user = |extra: &str, content: &str| {
            format!(
                r#"{{"type":"user","uuid":"u-{n}","timestamp":"2026-10-14T09:00:00.123Z","cwd":"/home/k/src/widgets","message":{{"role":"user","content":{content}}}{extra}}}"#,
                n = content.len()
            )
        };
        let file = [
            user("", r#""Fix the flaky auth refresh test""#),
            user("", r#"[{"type":"text","text":"Then open a PR"}]"#),
            user("", r#"[{"type":"tool_result","tool_use_id":"t","content":"ok"}]"#),
            user(r#","isSidechain":true"#, r#""subagent brief""#),
            user(r#","isMeta":true"#, r#""meta""#),
            user("", r#""<command-name>/clear</command-name>""#),
            user("", r#""use key sk-ant-abc123""#),
            r#"{"type":"assistant","uuid":"a","timestamp":"2026-10-14T09:00:00Z","message":{"role":"assistant","content":"Done"}}"#.into(),
            "not json".into(),
        ]
        .join("\n");
        let (lines, secret) = transcript_lines(file.as_bytes(), "-home-k-src-widgets", now());
        assert_eq!(
            texts(&lines),
            ["Fix the flaky auth refresh test", "Then open a PR"]
        );
        assert_eq!(secret, 1);
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["locator"], "widgets");
        assert_eq!(first["captured"], "2026-10-14T09:00:00Z");
        assert_eq!(first["feeder"], "transcript");
    }

    #[test]
    fn transcript_files_skips_symlink_project_and_file() {
        let tmp =
            std::env::temp_dir().join(format!("fatfish-transcript-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let project = tmp.join("-home-k-src-ok");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("ok.jsonl"), "{}\n").unwrap();

        // Symlinked project dir (would escape / cycle if followed).
        let other = tmp
            .parent()
            .unwrap()
            .join(format!("fatfish-transcript-outside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&other);
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("secret.jsonl"), "{}\n").unwrap();
        std::os::unix::fs::symlink(&other, tmp.join("-escaped-project")).unwrap();

        // Symlink file inside a real project.
        std::os::unix::fs::symlink(other.join("secret.jsonl"), project.join("link.jsonl")).unwrap();

        let found = transcript_files(&tmp);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].0.ends_with("ok.jsonl"), "{found:?}");
        assert!(
            !found
                .iter()
                .any(|(p, _)| p.ends_with("secret.jsonl") || p.ends_with("link.jsonl")),
            "{found:?}"
        );
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_dir_all(&other);
    }
}
