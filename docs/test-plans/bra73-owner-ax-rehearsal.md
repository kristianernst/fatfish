# Bounded native owner AX rehearsal

BRA-73 adds an explicit synthetic-only native launch mode. `owner-controls`
continues to use manually entered synthetic markers. No environment variable
turns that command into live acquisition. This rehearsal is not personal
authorization or an M1 release gate pass.

After George approves the exact signed build and synthetic scope, the operator
uses a dedicated TextEdit document and a new disposable journal directory. Keep
the established signed fixture and original journal untouched. The native
owner reads the existing Data Protection Keychain fixture key; it never creates
or replaces a key/store to recover a failure. No command requests AX permission.

```sh
# Use Activity Monitor or pgrep -x TextEdit to obtain the actual process PID.
"$PROBE" owner-ax-discover "$TEXTEDIT_PID"
"$PROBE" owner-ax-check "$TEXTEDIT_PID" "$PROCESS_START_NS" "$AX_IDENTIFIER"
"$PROBE" owner-ax-rehearsal create "$LIBRARY" "$NEW_DIRECTORY" \
  "$TEXTEDIT_PID" "$PROCESS_START_NS" "$AX_IDENTIFIER" 600
# Close first. This explicit reopen starts Paused and creates a fresh time bound.
"$PROBE" owner-ax-rehearsal reopen "$LIBRARY" "$EXISTING_DIRECTORY" \
  "$TEXTEDIT_PID" "$PROCESS_START_NS" "$AX_IDENTIFIER" 600
```

Discovery and binding checks read only process/window metadata, never `AXValue`,
title or document path. Discovery returns `process_start_ns` and at most 32
windows' unique nonempty `AXIdentifier` values. With only the dedicated trial
document open, use its sole unique identifier; multiple windows require the
operator to close unrelated documents and repeat discovery. Do not guess which
identifier belongs to which document. These identifiers are operational input,
not evidence to attach or log elsewhere. Discovery reports `content_read=false`
and does not request trust. No unique identifier means the trial is blocked.
Supply the exact start time and identifier, not a title or CG window number.
The process must resolve to
`com.apple.TextEdit`. Missing/duplicate identifiers, PID reuse, missing trust,
or uncertain attribution deny. Identifier availability on the operator's
TextEdit build remains a native prerequisite. There is no frontmost/title/tree
fallback. Neither metadata command certifies document identity or capture approval.
A different process/window requires a new launch and explicit enrollment;
stored enrollment cannot silently authorize the newly bound source.

Enroll grants only that native window. Start permits a common-mode timer to
request a sample every 0.5 seconds. Add marker is unavailable. Pause stays
Pausing until Wait for ack. Stop is independent in the menu bar. Revoke also
pauses, so Enroll alone cannot restart sampling. Close stops and terminates.
Inspect/search read the same encrypted journal; the UI shows at most ten
512-byte UTF-8 previews, marked when truncated. Search still covers full text.
Forget clears retained data and search for the current source.

The duration is 1–600 seconds of the owner's monotonic clock, including paused
time. It starts when the owner opens, not on Start. Policy admission, claim,
post-acquisition validation and the writer's commit recheck all check the same
deadline. Restricting a policy deadline can only shorten it. Expiry, native
session/key/AX permission loss, binding loss, or a failed commit blocks this
launch, cancels pending work, clears owner views, and releases the journal even
if the pause barrier fails. No wake, new permission, or timer resumes it.

Before persistence, the owner revalidates process/window metadata after AX,
then runs a side-effect-free native session/lock-hint/Keychain/AX-trust check.
The callback runs while Rust borrows the owner; it must not signal, call owner
FFI, pump events, or otherwise reenter Rust. Epoch and deadline checks follow it.

AX remains synchronous on the AppKit thread: the existing 50 ms per-call and
250 ms traversal budgets apply, including a separate metadata revalidation.
The timer is not an immediate lock/stop detector. OS delivery, native calls,
Keychain access and disk work leave timing gaps; measure them on the exact
signed build. Do not infer physical gate coverage from these software checks.

Runtime sample diagnostics contain counts, timing, coarse reasons and configured
bounds. They omit payloads, document titles/paths, window identifiers and
content-type claims. The run manifest records approved content type; code
cannot infer it. Record latency, CPU/RSS and journal growth externally without
payloads. Browsers, ScreenCapture, audio and unattended work remain outside scope.

```sh
env -u FATFISH_LIVE_AX cargo test --locked --lib rehearsal -- --nocapture
sh scripts/check.sh
shasum -a 256 -c SHA256SUMS.txt
```

The tests inject synthetic AX trees through test-only constructors. Require
`OWNER_AX_REHEARSAL_SYNTHETIC_PASS`, `live_ax=false`, `capture_enabled=false`.
They cover window-policy denials before acquire, ambiguous/missing bindings,
authority loss before/after acquisition, expiry after acceptance before commit,
pause/stop/revoke/close, native barrier clearing, paused reopen, forget/search,
and bounded escaped previews. Neither these tests nor an ad-hoc native build
establish actual AX, Keychain, lifecycle, or sustained-use evidence.

For the new exact executable, complete the BRA-64 synthetic rehearsal and
applicable signed-fixture/physical rows using the native-session manifest.
Earlier `4cedf7c` observations remain evidence for that executable only. George's
exact-build/scope sign-off and Kristian's separate personal authorization remain
required before any later personal session; this mode supplies no bypass.
