# CI notes (fatfish)

## Workflows

- `probes.yml` — synthetic M1.0 native/Rust probe path (existing)
- `ci.yml` — rustfmt, clippy, and test as separate jobs with cargo cache and step-summary timing breadcrumbs

## Branch protection (owner)

In GitHub → Settings → Branches → rule for `main`, require these status checks before merge:

- `rustfmt`
- `clippy`
- `test`
- `probes` (from Synthetic M1.0 probes)

Do not enable force-push to `main`. Kristian owns merges. Assistants may merge only after the Codex review gate passes and Kristian explicitly approves the merge.

## Build-time audits

Job summaries emit `*_start` / `*_end` UTC stamps. A future nightly audit can scrape Actions run timings without changing product code.
