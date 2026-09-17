# Owner-ui serve: skip pagehide close

- Date: 2026-09-17
- Session: bc-2a75a307-b605-528b-91dd-19954c99b929
- Related issue: BRA-63
- Area: owner-ui serve

## What we hit
P2 asked browser close to stop the recorder. `pagehide` / `sendBeacon` POST `/close` also fires on refresh and would tear down `owner-ui serve`.

## Why it matters
Serve is the Linux review surface. Killing it on refresh is worse than leaving the recorder running until explicit Stop/Close.

## Options / tradeoffs
- pagehide → `/close`: stops on tab close, also on refresh
- CSRF token + beacon: still refresh-kills unless we distinguish unload kinds
- Native AppKit window close already stops; the HTML note is aspirational

## Recommended next step
Leave HTML serve without pagehide. Revisit only if serve becomes a real owner surface.
