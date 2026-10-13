# Agents

fatfish keeps a local encrypted journal and serves it back as context.
`capture_enabled` is the person's per-source consent, not a sign that an item is stored.

Status JSON stays `v` 1. `sources[].state` is `live`, `idle`, `failed`, `enabled`, `paused`, or `off`.
`paused` and `off` are consent, not coverage gaps, so status and context exit 0 for those states.
A source that was never configured, and has no retained items, is omitted. Items with no consent row are listed as off, with the upgrade hint. An open gap on a never-configured source still shows, without listing it as consented.

## Never
- Enable, disable, pause, or resume a source. The command is `fatfish source enable|disable|pause|resume git|notes|window`, and it is the person's.
- Run `init` on your own, or `forget` unless explicitly asked.
- Ingest is refused until that source is enabled. Do not turn it on yourself.
