# SP-03 checker must accept completed evidence

- Date: 2026-09-17
- Session: bc-93c01e1b-6abc-524a-a57e-541a0f17cd45
- Related issue: BRA-60
- Area: `scripts/sp03_evidence.py`

## What we hit
`check.sh` invoked the evidence checker, which refused matrix `PASS` / profile `RENEWED`. That certified only the empty template.

## Why it matters
After Kristian fills the matrix, CI would fail honest completed evidence.

## Options / tradeoffs
Keep a hard “committed file stays NOT_RUN” gate (blocks invented PASS, also blocks real PASS) vs split template self-test from `validate()` (completed evidence can pass; well-formed fabricated PASS can also pass).

## Recommended next step
Keep `validate()` evidence-shaped. Template honesty is `template_self_test()` on the untouched file only. Do not re-add an unconditional NOT_RUN reject to `check.sh`.
