# Locked Demo resume/again must not start capture

- Date: 2026-09-19
- Session: `bc-ed41e136-8716-532b-b636-58d7200ac323`
- Related issue: [BRA-88](https://linear.app/brainf/issue/BRA-88/owner-session-shell-ui-enrollstartcapturepauseackrevoke)
- Area: Owner HTML inspector Locked recovered Demo

## What we hit
Explore-16 Locked Demo reused live `q=resume` / `q=again`. With an enrolled source, Demo exploration called `locked()` → `start()`/`poll()` from Idle or Paused.

## Why it matters
Same class as Crash/Suspend Demo remedi: Demo preview must not activate the recorder. Live Resume / Start again stay origin-checked POST.

## Options / tradeoffs
Presentation-only `q=resumed` / `q=started` flip `locked_demo` only. Keep mutating `resume`/`again` on the live plate.

## Recommended next step
New recovery-style plates: Demo selectors use a distinct non-mutating arg. Add an Idle+enrolled and Paused+enrolled Demo cannot-start test before Ready.
