# Linux host cannot execute live macOS AX

- Date: 2026-09-17
- Session: `bc-005eb2a6-21f8-53b1-978e-a5f8f5adaa6e`
- Related issue: BRA-61
- Area: M1.3 native text

## What we hit

This Cloud Agent is Linux. `AXUIElement` / `AXIsProcessTrusted` are not
available. BRA-61 still needs a real AX path, not FakeAdapter acceptance.

## Why it matters

A Linux-green `check.sh` can prove bound acquisition, policy-before-read,
budgets, exclusions, and pause/revoke/restart/forget. It cannot prove a live
TextEdit Accessibility read.

## Options / tradeoffs

- Fake AX as the slice oracle: rejected. Precursor BRA-49 already did software E2E.
- Shared tree walker plus `cfg(macos)` AX copy of the bound pid/window: chosen.
- Launch TextEdit from Linux CI: impossible.

## Recommended next step

Mac operator on a dedicated test account: Accessibility trust,
`FATFISH_LIVE_AX=1`, synthetic TextEdit document only. Do not merge from this
lane.
