# FatFish — Milestone 1
## Private, multimodal work capture for one person

**Developer specification · RFC 0001 · Revision 0.1 · September 11, 2026**  
**Working title:** FatFish. **Owner:** Kristian. **Status:** proposed implementation baseline; not an implemented or security-audited product.

> Build a recorder worth trusting before building a memory worth consulting.

This milestone creates a faithful, inspectable record of approved work on one Mac. Text is a first-class modality. Images are a first-class, optional modality with separate authorization. The recorder must remain useful without a language model, a cloud account, a server, or a network connection.

“Perfect” is an engineering aspiration, not a claim of universal coverage or zero risk. In this specification it means: correct attribution and boundaries; explicit gaps; preserved useful detail; bounded resource use; and verifiable control over persistence and deletion. A missing observation is preferable to capturing a forbidden source or inventing a successful capture.

## Read this first

**Chosen implementation:** a portable Rust core, Rust macOS adapters, SQLCipher with FTS5, and a thin SwiftUI/AppKit inspector. The Swift shell links the Rust library in-process; it is not a web frontend or a separate backend. A browser-native-messaging relay is the one planned auxiliary process. Python, a bundled JavaScript runtime, model inference, and vector search are not required in this milestone. The browser extension runs in the user's existing browser.

**The milestone is complete only when:** an approved work session can be replayed as text and optional images with provenance, gaps, and policy explanations; exclusions cannot be bypassed through another adapter; and all release gates pass on the declared macOS/application matrix.

**Important limitation:** desktop state, application text, and screen pixels are not read atomically. “Checked twice” does not prove that a window did not change between checks. The design suppresses ambiguous captures, records modality timing separately, and prohibits automatic browser/editor screenshots where fine-grained exclusions cannot be enforced. It does not claim a universal detector of secrets.

**Document conventions.** MUST and MUST NOT define release requirements. SHOULD allows a documented deviation with a reason and a test. Numbers marked *initial target* or *initial default* are proposed budgets, not measured performance. `[Sxx]` references point to primary documentation in the source register. Native behavior that has not been verified is recorded as an explicit implementation spike, not presented as a platform guarantee.

**Companion files.** The handoff contains an observation JSON Schema, valid synthetic examples, a safe policy example, an illustrative SQL migration, a requirement/test matrix, and editable diagrams. These support implementation; they are not a working recorder.

## 1. Product contract and scope

### 1.1 The user outcome

After an ordinary approved work session, the owner should be able to answer: what sources were open, what relevant text or visual state was captured, which revision was observed, when it was observed, and what was intentionally or technically missed. The system must not infer that visible text was authored by the owner or that time with a window active represents productive work.

The immediate output is a private work journal. Future memory, project reconstruction, selective questioning, and procedural learning consume that journal. They do not belong inside the capture path.

### 1.2 Included in M1

M1 includes source enrollment; explicit text and visual grants; foreground observation; accessibility capture for supported native applications; a Chrome/Chromium reference extension for approved pages; optional window snapshots; policy evaluation before persistence; encrypted local storage; deduplication; keyword search; a timeline and evidence inspector; immediate pause; forget-period/source controls; retention and quota management; diagnostics without captured content; and signed-build validation.

Images MUST actually work in the milestone; a nullable image field alone does not satisfy this requirement. Required visual paths are reviewed one-shot capture and separately enabled automatic snapshots for fully approved, tested native windows. Browser and fine-grained editor visuals use the reviewed path only. Unsupported paths remain visibly unavailable.

The first release targets **one user, one Mac, one active desktop session**. A workspace label separates personal and individually approved work contexts without providing multi-user tenancy or organizational sharing.

### 1.3 Deliberately excluded

No audio, microphone, webcam, continuous video, keystroke recording, clipboard history, global filesystem crawl, browser-history import, inbox synchronization, background-tab scraping, autonomous actions, employee analytics, cross-device synchronization, company publication, LLM summaries, embeddings, or personal-profile generation. No terminal-history ingestion. A manually entered note may be attached to an observation, but it is not an inferred memory.

An editor adapter is a **conditional extension within the milestone**: ship it only after the baseline native/browser/visual paths pass their tests. Its interfaces are specified so it can replace weaker generic capture without redesigning storage. M1 does not require supporting every editor or browser.

### 1.4 Three levels of success

| Level | Meaning | Release status |
|---|---|---|
| Capture correctness | Evidence is authorized, attributed, bounded, and faithfully represented. | Required in M1. |
| Recall usefulness | The owner can locate captured evidence and resume a task. | Required as a human evaluation, without generative answers. |
| Expertise transfer | Another person can complete a task from learned procedures. | Future milestone; not implied by successful recording. |

## 2. Non-negotiable invariants

| ID | Invariant |
|---|---|
| INV-01 | No content capture starts until the relevant source and modality are enabled. OS permission is not product consent. |
| INV-02 | Deny rules override allow rules. Unknown required identity, malformed policy, or ambiguous workspace means deny. |
| INV-03 | A finer-grained exclusion cannot be bypassed by a coarser adapter, screenshot, fallback, cache, thumbnail, or export. |
| INV-04 | Only the policy engine can construct a persistable representation. Raw candidate data has no persistence or logging interface. |
| INV-05 | After a pause/revoke operation is acknowledged, no new observation from the revoked epoch can commit. Late native callbacks are discarded. |
| INV-06 | Every representation retains its source identity, capture interval, modality, projection version, and quality limitations. |
| INV-07 | Text and images are individually authorized. Enabling one never implicitly enables the other. |
| INV-08 | No content-bearing network egress, remote telemetry, cloud fallback, or content download occurs in the recorder. |
| INV-09 | No intentionally written plaintext evidence, image file, thumbnail, search index, or content-bearing diagnostic exists outside the encrypted store. |
| INV-10 | Capture gaps and truncation are explicit. The journal never fabricates continuous coverage. |
| INV-11 | Readability, activity, authorship, intention, and successful task completion remain separate concepts. |
| INV-12 | Deletion removes live references, searchable text, images, and derived copies under application control; its physical-erasure limits are disclosed. |
| INV-13 | Queues, text sizes, pixel counts, traversal depth, database growth, and background work are bounded. |
| INV-14 | Data is private-local by default. A future sync/export/share subsystem cannot treat this as publication permission. |

These invariants apply to all modes and adapters. An experimental feature may reduce coverage or add explicit risk disclosures; it may not silently waive these invariants.

## 3. Architecture and process boundaries

![Architecture: authorized adapters pass through a common privacy and persistence boundary.](../../assets/01-architecture.svg)

*Figure 1. Logical components are mostly in-process modules. The browser relay exists because native messaging launches a host process; it owns no database or model.*

### 3.1 Recommended workspace layout

```text
fatfish/
  crates/
    capture-core/       # identity, policy, state, projections, limits
    capture-macos/      # AX, ScreenCaptureKit, session signals
    capture-store/      # SQLCipher, FTS, retention, transactions
    capture-ffi/        # narrow C ABI for the native inspector
    capture-relay/      # browser stdio <-> private local IPC
    capture-testkit/    # synthetic adapters, fault/replay fixtures
  apps/macos/           # thin SwiftUI/AppKit shell
  extensions/chromium/ # TypeScript, browser-owned runtime
  docs/                 # this spec and architecture decisions
  tests/fixtures/       # synthetic data only
```

Keep these as modules within fewer crates until compilation boundaries genuinely help. There is no requirement to create a framework, dynamic plugin loader, dependency-injection container, or microservice per box.

### 3.2 Responsibilities

The **coordinator** owns source leases, capture scheduling, and global state. A **lease** is a short-lived authorization tied to a particular source, policy version, and session. It is not permission to read arbitrary data from an application.

The **policy engine** is a pure, deterministic component. It consumes normalized identity and current settings, not model judgments. It returns deny, metadata-only, text, or visual capabilities plus restrictions. The same engine validates external adapter submissions.

The **adapter** reads one bounded source and returns a transient candidate. It cannot grant itself authority, update settings, or write the journal. Platform-specific objects never escape their documented thread/lifetime boundaries.

The **store** is the sole persistent writer. It accepts only approved projections and commits observation, payload references, search changes, and sequence allocation together. A projection is the content left after the configured filtering and masking, not a semantic summary.

The **inspector** is a read/control client of the embedded core. It renders text as inert text and images from memory. Its own windows are excluded to prevent the recorder from recursively recording its journal.

### 3.3 Stack and dependency policy

Use Rust with `serde`/`serde_json` for explicit contracts, `rusqlite` with a tested SQLCipher build, FTS5, a bounded channel implementation, and a vetted keyed digest implementation. Native calls use the `objc2` framework bindings. Those bindings expose the needed accessibility and ScreenCaptureKit types. [S05][S06][S17][S26]

Start with standard threads plus bounded channels and native run loops. An async runtime is not required for this workload; add one only when an implemented I/O need justifies it. Do not put blocking AX or database calls on the UI thread.

The Swift shell links a Rust static library through a small C-compatible interface. Calls such as `start`, `pause`, `set_policy`, `query_timeline`, `load_representation`, and `delete_range` carry owned data and explicit result/error values. Catch Rust panics at the boundary; do not unwind across it. No raw borrowed Swift pointer survives a call. The implementation must document which side frees each buffer and which thread receives callbacks.

Pin Rust, native dependencies, browser test versions, and the Xcode/SDK used for release. Record exact resolved versions and licenses in the build manifest. Do not paste arbitrary “latest” numbers into the specification and call them a tested combination.

### 3.4 Distribution target

The implementation baseline is Apple Silicon and APIs available on macOS 14 or later; filtered screenshot capture is available from macOS 14. Runtime availability checks are still required. [S02]

The **supported** OS matrix is narrower than the compilation deployment target: only versions actually tested on physical machines may be advertised as supported. M1 must include the owner's real macOS build and at least one additional tested build before broader distribution. Intel, Windows, Linux, Safari, Firefox, and mobile are future adapters, not inferred support.

Use a signed app bundle and a consistent signing identity for real permission tests. Login launch is explicitly enabled through the native service mechanism; signing/notarization and login registration need separate validation. They are not evidence that capture is safe. [S22][S23]

## 4. Threat model and honest guarantees

### 4.1 What the product must defend against

The primary risks are accidental capture of excluded material; a stale callback committing after pause; coarse screenshots bypassing fine-grained rules; a browser page spoofing source metadata; content leaking through logs or temporary files; loss or theft of an offline store; unexpectedly broad exports; and misleading attribution or silent data loss.

Malformed application text, hostile web content, broken adapters, crashes, full disks, and revoked OS permissions are expected inputs. A capture record is untrusted evidence, not an instruction to change policy or execute code.

### 4.2 What this design does not establish

It does not protect against a fully compromised operating system, a malicious program with equivalent user privileges reading unlocked process memory, an owner intentionally exporting data, or a malicious application lying about its own contents. It cannot guarantee that arbitrary screen pixels contain no sensitive information. It cannot guarantee forensic erasure from SSD wear-leveling, OS snapshots, swap, external backups, or copies outside its control.

An application-level workspace label is a policy boundary, not an independent OS sandbox. Separating modules is also not a security boundary. If protection against hostile local processes becomes a requirement, introduce stronger process/key isolation and a separate security review rather than overstate the current design.

### 4.3 Collection versus persistence

Source exclusions detectable from app identity or an approved origin are evaluated before reading content. Rules dependent on actual text or pixels can only run after those bytes have been acquired into transient memory. Documentation must say this plainly.

The guarantee is: **no intentional application-managed persistence of rejected content**, not “rejected content never touched RAM.” Native frameworks may retain or copy buffers outside Rust's control. Limit candidate lifetimes, avoid unnecessary copies, and wipe owned sensitive buffers where feasible without claiming that all OS copies have been erased.

### 4.4 Consent and purpose

Enrollment is by the owner. Nothing operates covertly or enrolls other employees. M1 provides no managerial console. Work involving other people's messages or client data still needs appropriate permission; the owner checking a box is not a legal determination. Organizational rollout requires a separate legal/security assessment and a new product specification.

## 5. Source identity and policy resolution

### 5.1 Identity must precede capture

A native process ID is temporary. Identify a running source with bundle identity, process ID, process-start/session identity, and a short-lived window token. Do not use window titles as authoritative identifiers. Titles and paths can themselves be sensitive; they remain transient until their metadata projection is approved.

Browser sources include the paired browser profile, browser-supplied tab/document/frame identity, normalized origin, and a separately filtered locator. An **origin** is scheme, host, and port, not an arbitrary URL prefix. Policy comparisons must use parsed canonical values, explicit subdomain handling, and boundary-aware path rules; `trusted.example.evil.test` is not `trusted.example`.

Editor sources include the approved workspace and a canonical resource URI. A path restriction must not be approximated from the editor's window title. Symlinks, case rules, multi-root workspaces, remote URIs, and untitled buffers require explicit handling or rejection.

### 5.2 Rule order

Global stop/session state is evaluated first, followed by hard excluded sources, workspace assignment, source identity validity, explicit deny rules, explicit allow rules, and modality-specific restrictions. The most restrictive applicable result wins. Multiple possible workspace assignments cause suppression rather than a guessed assignment.

An origin grant does not automatically authorize all frames embedded in the page. A workspace grant does not automatically authorize all local files. A screenshot grant does not permit text extraction from otherwise forbidden areas.

Policy is compiled and validated before activation. Invalid new policy leaves the previous valid policy intact while showing an error. Corrupted or unreadable persisted policy on startup disables capture; the recorder must not fall back to “allow all.”

### 5.3 Product modes

| Mode | Text | Images | Intended use |
|---|---|---|---|
| Off | None. | None. | Default before enrollment or while paused. |
| Text only | Approved source projection. | No capture requests. | Default enrolled mode. |
| Reviewed visual | As separately permitted. | One-shot candidate; preview and explicit save. | Canvases, charts, complex layout, fine-grained contexts. |
| Automatic visual | As separately permitted. | Rate-limited snapshots of fully approved native windows. | Explicit, tested whole-window opt-in. |

Enabling automatic visuals requires explaining that the whole selected window's content may be stored, including new content that later appears inside it. This is broader than a text rule. When finer content restrictions exist, automatic visuals are unavailable unless the implementation can conservatively enforce them; M1 uses the reviewed path instead.

### 5.4 Suggested defaults

Start with no enrolled sources. Each grant defaults to text only, local-private scope, and no publication/export permission. Deny credential managers, system authorization UI, login/lock surfaces, payment/authentication pages, and the recorder's own UI. `.env`, private-key material, secrets directories, terminal sessions, and unapproved remote workspaces are excluded in path-aware adapters.

These are safeguards, not a complete catalogue of sensitive data. An approved chat may still contain personal information. Users must understand what the source grant covers. A regex cannot convert an unrestricted recorder into a privacy guarantee.

## 6. Capture lifecycle, pause, and race handling

![Policy epochs and the capture state machine prevent stale work from committing after revocation.](../../assets/02-lifecycle.svg)

*Figure 2. A monotonically increasing authorization epoch invalidates queued work. Commit and pause acknowledgment share a serialized barrier.*

### 6.1 State model

Use a small explicit state machine: `disabled`, `ready`, `capturing`, `paused`, `session_blocked`, `permission_blocked`, `storage_blocked`, and `degraded`. “Degraded” reports an adapter problem while other independently approved adapters may continue; it never authorizes a new capture method.

Transitions to a blocking state revoke active source leases and cancel timers. The owner can distinguish “paused by you,” “source excluded,” “permission missing,” “session not verified,” and “storage unavailable.” A generic green indicator is insufficient when only some modalities work.

### 6.2 Capture ticket

Each request carries an unforgeable in-process ticket: current policy epoch, session epoch, source epoch, normalized source identity, allowed modality, maximum bytes/pixels, issue time, and expiry. External relays receive only a scoped session capability, never a ticket constructor or arbitrary permissions.

Before reading, the coordinator validates the ticket. After reading and projection, it validates again. For automatic capture the writer revalidates that ticket at the commit barrier. For reviewed images, a validated acquisition can transition to the frozen-candidate capability defined below. A mismatch discards the candidate and, where appropriate, emits a non-content gap reason.

A source epoch changes on activation, navigation/document change, window replacement, workspace reassignment, or relevant permission changes. Policy epoch changes on pause, grant/revoke, and policy edits. Native callbacks may arrive late; old tickets remain invalid even if the user resumes immediately.

### 6.3 Precise pause semantics

`pause()` first prevents new scheduling, revokes the epoch, and serializes against any commit already in progress. It then acknowledges the new paused state. A commit that completed before that barrier may remain in the journal; the inspector can offer “forget the last five minutes” separately.

The linearization point is the barrier acknowledgment, not the initial click. The UI may display “pausing” briefly. After acknowledgment, no old-epoch write may commit and no new capture request may start. An OS operation already issued may still deliver a buffer; its callback must discard it without persistence. Do not promise that an in-flight operating-system operation can always be canceled.

Control messages have priority over capture work. A full data queue cannot block pause or deletion. Never hold the pause/epoch lock while performing accessibility traversal, image compression, or other unbounded work.

### 6.4 Time-of-check/time-of-use limits

A **TOCTOU race** occurs when a property changes after it is checked but before it is used. Checking source A before and after a screenshot does not prove that source B was not briefly displayed between the checks. There is no atomic cross-application transaction covering page identity, AX text, and screenshot pixels.

Therefore, automatic browser screenshots and automatic editor screenshots under path-level restrictions are not permitted in M1. Reviewed visuals remain explicit, broader disclosures, never a silent fallback. Text adapters bind their captured snapshot to a document generation and reject stale submissions. For native whole-window capture, authorization covers all content of that window, with tests for cross-window leakage and known sensitive UI suppression.

### 6.5 Lock, sleep, and session changes

Pause on sleep, user-session deactivation, permission loss, and uncertain session state. Resume requires a freshly verified session and new source leases. No replay of queued pre-lock content is allowed.

Do not equate session-switch notifications, screensaver state, or display sleep with a complete lock detector. Apple exposes session activity notifications, but this specification does not claim they cover every lock path. [S24]

**SP-01 is release-blocking:** establish and test the exact lock/session detection strategy on supported signed builds, including keyboard lock, Apple menu lock, idle lock, fast user switching, closed-lid sleep, wake, and remote-session changes. Document any undocumented signal; it cannot be the sole basis of a claimed guarantee. Until this gate passes, unattended real-work capture is not releasable. On unknown state, stay blocked.

## 7. Scheduling and backpressure

### 7.1 Event-driven, bounded sampling

Use activation/focus, document/navigation, accessibility notifications, and a bounded fallback timer. Callbacks enqueue lightweight change hints rather than immediately traversing the UI. **Debouncing** combines a short burst of notifications into one later read; it reduces duplicate work without claiming to preserve every intermediate keystroke or state.

Initial defaults: settle for 350 ms after a relevant change; force a text attempt after at most 2 seconds of continuously changing eligible content; fallback text checks no more often than every 5 seconds; maximum one in-flight read per source. These are tunable after measurement.

A fallback revalidates foreground identity and permission. It must not enumerate every process or recursively scan all windows. Losing focus cancels pending work for the old source; never read its new background content to “finish the previous capture.”

### 7.2 Sampling versus complete history

The recorder samples meaningful states. Content that appears and disappears before the sampling deadline may be missed. Record eligible attempt counts, truncation, sampling intervals, and adapter failures so later consumers can see this limitation. Do not call the result a video, complete interaction trace, or exhaustive record.

An active window is not proof of attention. Optional idle detection may use a validated aggregate idle signal, not key-event logging; if a reliable low-permission signal is unavailable, label activity as foreground-only and continue under the conservative scheduling policy. Do not add Input Monitoring permission just to produce an attention score.

### 7.3 Queues and overload

Use separate control and data channels. Initial bounds: 128 lightweight hints, 32 projected text candidates, one raw image candidate, and at most two encoded image candidates. Also enforce a 32 MiB aggregate candidate-memory budget; item counts alone do not bound memory. Reserve capacity before acquisition and account for simultaneously owned raw, projected, and encoded buffers. All limits apply together: a frame that fits the pixel cap can still be rejected because its processing would exceed the aggregate budget. Native-framework allocations must be measured separately, not assumed to fit inside this accounting.

Hints for the same source may be coalesced. A captured, distinct approved revision must either commit or receive an explicit drop/gap status. Do not silently lose historical evidence while extending a misleading continuous interval.

When overloaded, first skip automatic images, then coalesce hints, then record that eligible content was missed. The system does not use unlimited buffers, plaintext spill files, a second collector instance, or a cloud service to catch up.

### 7.4 Native call failures

AX calls run off the UI thread and use both API messaging timeouts and an overall traversal deadline. A native timeout mechanism exists, but it does not replace application-level budgets. [S08]

After repeated timeouts, open a per-source circuit breaker: stop retrying for a cooldown and show the failure. A **circuit breaker** is a temporary refusal to make more calls to a repeatedly failing component. Do not create a new thread for each hung request. A persistent native-call hang may require a supervised helper in a subsequent architecture revision; measure and decide explicitly.

## 8. Native accessibility adapter

### 8.1 Acquisition contract

Use `AXObserver` notifications for a tested subset of relevant changes and `AXUIElement` reads for the foreground source. Check accessibility trust explicitly. These APIs and their Rust bindings are available, but per-application support remains an empirical compatibility question. [S06][S07]

Start from the focused window or explicitly selected content subtree, not an unrestricted system-wide traversal. Inspect roles and sensitivity indicators before reading leaf values where possible. A secure-entry role, unknown input classification, or an excluded subtree yields suppression, not a request to another API for the same value.

Initial limits: 2,000 visited nodes, depth 24, 256 KiB approved UTF-8 per snapshot, and a 250 ms overall traversal budget. Apply per-call timeouts below that budget. Prioritize visible content regions and preserve ordering. Record which limit caused truncation. A completed API call is not proof that all on-screen text was returned.

### 8.2 What is retained

Retain approved text blocks with ordering, role/category, source identity, observed bounds when reliable, and visibility confidence. Keep heading/message/editor regions distinguishable without retaining the entire accessibility tree. Arbitrary attribute bags often contain redundant or sensitive data and are forbidden in persistent records.

Visible native text can include offscreen or hidden accessibility nodes. Mark coverage as `viewport_estimate`, `window_text`, or another precise declared extent. If a source is configured as strict visible-only and visibility cannot be determined, omit the uncertain blocks. Do not label an accessibility subtree “exactly what the user saw.”

Do not read password values. Editable text is off by default, except for explicitly enrolled draft/editor regions. A captured draft is `draft_unsubmitted`; it is not `sent`, `approved`, or `authored_by_owner` merely because the field is focused.

### 8.3 Browser and editor routing

When a browser is recognized, generic AX content capture is disabled in favor of the browser adapter. If that adapter is missing or disconnected, show browser capture unavailable. Do not capture address-bar text, titles, or page text as a shortcut around origin policy.

When an editor has file-level exclusions, generic AX capture of that editor is likewise disabled unless it can independently prove the active resource scope. Installing a richer adapter should not increase access by accident. Automatic images obey the same source-routing constraints.

### 8.4 Supported-application registry

Keep a versioned registry of tested app/OS combinations with supported modalities, coverage extent, known omissions, and visual eligibility. The registry describes capabilities, not automatic source permission. Unknown apps require explicit enrollment and remain conservative; unsupported adapters never silently claim full coverage.

## 9. Browser adapter and relay

### 9.1 Permission model

Use a Manifest V3 extension for one reference Chromium browser. Request optional host access only for origins the owner enrolls. `activeTab` provides temporary access after a user action; it is not the passive permission model. Use it only for the reviewed screenshot flow. Set `incognito` to `not_allowed`. [S10][S11][S12]

Do not request history, cookies, downloads, clipboard, or broad request interception. Do not use `<all_urls>` as a granted default. The extension stores configuration and pairing material only; it must not persist page text, images, or capture queues in browser storage or sync.

### 9.2 Content extraction

The content script extracts approved visible text from the active top-level document into ordered blocks. DOM means the browser's structured page representation. Content scripts can access it, but this is not a guarantee of useful semantics for every site. [S09]

Exclude hidden nodes, script/style text, form inputs, password/credential fields, and user-marked regions. Allow content-editable drafts only through a separate explicit grant and label them as unsent. No background tabs, prerendered documents, browser internals, extension pages, developer tools, or unapproved embedded frames.

Shadow DOM, canvas, cross-origin frames, virtualized lists, and page-specific layout may limit extraction. An image can preserve approved visual information that text does not capture, but it is not a reason to bypass image authorization. Do not fetch image URLs, attachments, hidden pages, or full documents from the network.

### 9.3 Trusted metadata path

The content script sends text to the extension service worker. The worker derives identity from browser-supplied sender metadata, not the page payload. Validate extension identity, top-level frame, active document generation, active tab, focused browser window, enrolled origin, and non-private context. Browser sender metadata includes fields useful for document and origin binding. [S14]

The extension sends a deliberately bounded transport envelope; it is still an untrusted candidate, not a persistable core object. This is the only allowed candidate serialization path and must never be reused for logging or spill-to-disk. The Rust core revalidates the normalized grant and the freshness of the approved snapshot. A page may spoof its title or content, but it cannot set `workspace_id`, enable a modality, change retention, or choose its own permission epoch. Avoid `window.postMessage` or DOM events as a privileged command channel.

For single-page application navigation, capture the route/locator generation in the same snapshot operation and invalidate it on changes. Filter query strings, fragments, access tokens, and credentials from stored locators. Retain only explicitly approved query keys. Exact path locators may be useful but are sensitive and remain encrypted.

### 9.4 Relay and IPC

Chrome native messaging launches a host and communicates over framed JSON on stdio. Its documented directional limits are not the application's safe operating limits. Use a persistent connection rather than spawning a process per observation. [S13]

The relay is a small Rust binary. It validates the permitted extension caller and forwards bounded messages to the resident core through a private local endpoint. The endpoint must have owner-only access, a per-install pairing capability, a protocol version, strict message length limits, and peer/session validation appropriate to the platform. No listening TCP/HTTP port is required.

App-defined limits: text envelope at most 512 KiB; explicit image upload at most 6 MiB encoded/base64 envelope with declared decoded size; reject oversized or unknown messages before allocation. A native-message caller argument and filesystem permissions are not defenses against an already hostile same-user process; do not claim otherwise.

No arbitrary SQL, path reads, shell commands, policy writes, journal search, or content export are exposed to the browser relay. It may submit enrolled observations and receive acknowledgment/health information only. A disconnected relay holds at most a small, short-lived RAM queue and drops stale work rather than writing a spill file.

### 9.5 Private browsing and coarse bypass

The extension cannot run in private mode by manifest policy. Independently, the native recorder never samples browser pixels or AX text automatically. Therefore a private browser window cannot become visible to a more permissive fallback. Inability to distinguish a browser window or profile means suppress, not reuse the last known approved tab.

## 10. Images as a first-class modality

![Visual capture is separately authorized, processed in memory, and committed only as an approved representation.](../../assets/03-visual-policy.svg)

*Figure 3. Automatic and reviewed visuals share the same persistence gate. Reviewed capture does not authorize forbidden sources; ambiguous pixels require rejection or explicit allowed-region editing.*

### 10.1 Why images are included

Text alone cannot represent every relevant diagram, chart, layout, canvas, selected visual region, or rendering error. The journal should preserve that evidence when the owner permits it. An image is useful even before OCR or a vision model exists.

A screenshot is not a semantic description. Store the image, its capture extent and timing, and its policy history. Do not invent captions such as “fixed the diagram.” The inspector can show an optional user-supplied note and nearby text from a compatible capture group.

### 10.2 Required native image path

Use ScreenCaptureKit's filtered single-frame API and a window-specific filter. Do not capture the whole desktop and then crop it as the routine implementation. The framework provides a window filter and a screenshot API; exact shadow, overlay, occlusion, and scaling behavior must be verified in SP-02. [S02][S03][S04]

Default to the enrolled foreground window, no audio, no microphone, no cursor, no desktop wallpaper, no other displays, and no unrelated windows. A window that is minimized, replaced, not eligible, or identity-ambiguous is skipped. Full-display capture is out of scope. Multi-monitor support means correctly handling the chosen window's geometry, not recording every display.

A selected-window capture may differ from physically visible pixels under occlusion. Label it `window_surface` unless visibility was established more narrowly. Do not infer that the owner read every captured pixel. System capture permission may be broader than the requested window; product policy still determines what the app asks to capture.

### 10.3 Reviewed capture

The user invokes a shortcut or inspector action; the core validates source and screen-capture permission; a candidate is acquired into memory and shown in a native preview. The user may crop and apply opaque masks, then save or cancel. Nothing enters the journal until explicit save and a final policy check.

Preview does not override a hard deny. A denied source cannot be saved merely because the user clicked the capture shortcut. To change a persistent source grant, the owner must use the settings path. Preview approval is specific to this candidate and expires after 60 seconds; it does not enable future recording. Pausing, revocation, session loss, or expiry discards the candidate.

Before opening the inspector, the coordinator may convert a valid acquisition into a **frozen-candidate review capability**. It binds the specific in-memory image, verified acquisition provenance, source grant, workspace, current policy/session epochs, and a monotonic expiry. Opening the recorder's own preview changes foreground focus; that focus-only change must not invalidate an otherwise valid frozen review or authorize another source read. Save rechecks current policy, session, source-grant validity and this candidate capability, not whether the old source is still foreground. Source changes before the freeze, a changed grant/workspace, pause, deletion invalidation, or expiry reject it. Crop/mask edits remain bound to that frozen image. This special path cannot be used to reschedule capture or read a live page.

The preview shows the source, capture time, destination workspace, retained region, and image retention. It warns that masks cover only selected regions and do not detect every secret. The UI must never write an autosaved preview or use a disk-backed external viewer for the candidate.

### 10.4 Reviewed browser visuals

Use a deliberate browser action on an enrolled, non-private, approved page. A browser viewport screenshot may include pixels from frames or overlays that text policy excludes. Therefore the image is reviewed, and all unapproved or uncertain regions must be masked/cropped conservatively. If boundaries cannot be established, refuse save rather than assume same-origin text permissions cover all pixels.

Bind preview to the actual image acquired, not a live page that continues changing. Revalidate tab/document metadata, but acknowledge that identity checks do not eliminate all visual races. If the captured image's provenance is ambiguous, discard it. A fine-grained strict policy may disable browser visuals entirely. No automatic browser screenshots ship in M1.

### 10.5 Automatic native visuals

Automatic images are a separate explicit per-source grant for an application/window whose full content is allowed. Initial minimum interval: 15 seconds; capture only after a relevant settled change or an allowed slow visual check. Visually rich sources with no useful AX changes may use that bounded visual timer. On battery or thermal pressure, lengthen the interval or suspend images with visible status.

Record an initial state and changed states; do not store a frame merely because a clock ticked. Use exact post-mask pixel fingerprints to remove identical frames. A perceptual similarity score may help prioritization later, but must not discard a changed code token or number merely because the overall image looks similar. No similarity-only deletion of evidence in M1.

Automatic capture is unavailable for browser windows, editors requiring path-level exclusions, password/authorization UI, or any source where policy depends on unavailable finer identity. The owner is approving the full permitted native window, not a promise that the app understands every item inside it.

### 10.6 Pixels, masks, and encoding

Process pixels in memory. Initial limits: 8 million input pixels, 32 MiB uncompressed RGBA, and 4 MiB encoded image payload. The combined candidate budget remains authoritative. Reject or request a smaller region if limits are exceeded. Do not silently downscale tiny text into unreadability just to meet quota.

Encode a metadata-stripped, sRGB, lossless PNG in M1. This favors clarity and minimizes codec choices. Record original and stored dimensions, source scale with its reference coordinate space, crop rectangle, masks, and any explicit transform. The M1 contract uses crop-only geometry with no resampling: stored dimensions must equal the crop dimensions. An extension that adds scaling or rotation must version the transform contract rather than silently change that relationship. A future codec change is versioned and must pass text/diagram legibility tests.

Masks are destructive opaque fills applied **before** hashing, compression, thumbnail creation, or storage. Blur and pixelation are not approved redaction methods. The unmasked original is never retained as a hidden layer or alternative attachment. Cropping must allocate/export only the approved output pixels, not a file containing recoverable surrounding pixels.

Native display coordinates, window points, browser CSS pixels, and image pixels are different coordinate spaces. Every transform records origin, scale, and bounds. Clamp and round masks outward. On missing transforms, stale geometry, mixed scaling, or uncertain regions, suppress the image. Test negative display origins, Retina scaling, window moves, zoom, clipping, and rotations where supported.

### 10.7 OCR and vision are not prerequisites

OCR means recognizing text in pixels. M1 stores and displays images without requiring OCR. No local vision model or language model is bundled for capture or privacy filtering. Image search initially uses time, source, and adjacent approved text.

A later on-device OCR feature must consume only already approved images, inherit their scope and deletion lineage, and label its text as machine-extracted. It must not be sold as proof that images are free of secrets. If used before persistence for defense in depth, it still cannot replace source restrictions and review.

## 11. Optional editor adapter

A VS Code reference adapter may use document-change, document-save, editor-focus, and visible-range events. The API's visible ranges are vertical ranges and explicitly do not establish exact horizontal visibility; retain that distinction. [S15]

The default capture extent is `editor_visible_lines`, not `full_document`. An explicit draft grant permits unsaved buffer snapshots after debouncing. Full-document capture is a different grant and is not inferred from opening a file. `file://` resources under approved canonical roots are the first supported scheme; remote and virtual resources default to deny.

No whole-repository ingestion, Git history scan, terminal transcript, environment-variable capture, or automatic command execution is introduced by installing the adapter. `.env` and key exclusions apply before reading matching buffers. A background change by an agent is not owner authorship; default actor is `unknown`. Save means the editor reported saving, not that the code is correct or that a task succeeded.

When this adapter is unavailable, generic native capture must not bypass file policies. A user choosing to approve an entire editor window is a separate, explicitly broader policy decision; do not quietly make it for them.

## 12. Observation and representation model

![Observations link source identity to immutable approved payloads, while repeated sightings reuse content without erasing chronology.](../../assets/04-data-model.svg)

*Figure 4. Timing and provenance belong to observations; bytes belong to reusable payloads. Text and image representations may share a capture group but retain independent acquisition times.*

### 12.1 Core vocabulary

An **observation** is a recorded capture of a particular source during a bounded interval. A **representation** is a modality-specific view of it, such as ordered text blocks or a window image. A **payload** is the approved byte content stored once. A **capture group** associates compatible observations without claiming atomic simultaneity. A **gap** records why expected eligible evidence was not retained, without persisting forbidden source details.

An observation is append-oriented for normal use but deletable for privacy. “Append-oriented” is not a requirement to keep personal data forever. Store schema versions separately from content-projection versions so that changing a filter does not silently reinterpret older records.

### 12.2 Required metadata

Each observation records a random globally unique ID, installation/device ID, commit sequence, boot/session ID, wall-clock UTC capture start/end, monotonic timing, workspace, source reference, adapter/version, authorization epochs, trigger, representations, and quality status. Sequence numbers and nanoseconds are decimal strings at JSON boundaries to avoid JavaScript integer precision loss; storage may use checked signed 64-bit integers where appropriate.

A monotonic clock measures elapsed time without following wall-clock corrections. It is comparable only within the declared clock domain/boot. Wall time is for human timelines; the commit sequence gives local total order. Future cross-device ordering must not pretend wall clocks are perfectly synchronized.

Source references distinguish app identity from document identity and record the verification method. A title is descriptive metadata, not an authority. Unknown actor is the default. Captured quotes, drafts, generated code, and other people's messages must not be normalized into “the owner said.”

### 12.3 Quality states

Use explicit statuses such as `complete_for_extent`, `partial`, `truncated`, `unsupported`, `redacted`, and `unavailable`. “Complete for extent” means the adapter completed the declared bounded view, not the entire application or document. Record machine-readable reasons and limits.

If text and an image differ by more than 500 ms, or source/geometry epochs differ, do not package them as a synchronized pair. They may be separate neighboring observations. Even a pair within that interval remains **time-adjacent**, not atomic ground truth. The schema retains each acquisition interval and a `temporal_relation` value.

Historical `modality_status` records availability at capture time. Current retention availability is a separate read-model field (`retained`, `expired`, or `deleted`); an expired image must never be displayed as still available merely because its historical capture succeeded.

A text observation can commit while its optional image fails; the inspector must show image unavailable rather than imply visual coverage. A candidate with no approved representation becomes a coarse gap, not an empty successful observation.

### 12.4 Text representation

Preserve approved source text without semantic rewriting. Blocks retain order and selected structural roles. Do not lowercase, translate, paraphrase, collapse code indentation, or discard meaningful whitespace from the canonical representation. A separate search projection may tokenize differently. UTF-8 byte offsets are explicitly distinguished from Unicode code points and browser UTF-16 offsets.

Redaction creates a new approved projection with a redaction manifest. The record may indicate how many regions were removed, but it must not contain original sensitive text, secret hashes in logs, or reversible substitutions. Preserve enough surrounding structure to avoid misleading interpretation.

### 12.5 Deduplication without losing history

Fingerprint **post-policy** payloads, incorporating workspace, modality, encoding/projection version, and approved content. Use scope-local keyed hashing; keys and hashes remain protected. BLAKE3 exposes a standard keyed-hash function for this purpose. [S26]

Unchanged content can reuse a payload while a new observation records a later visit. Do not deduplicate across workspaces or across incompatible policy projections. Repeated exposure is not independent corroboration. Content expiry is based on authorized observation references, not a global hash that keeps forgotten material alive indefinitely.

Avoid delta-only storage in M1. An image/text revision should be recoverable without a long fragile chain. Future delta compression must preserve independent deletion and recovery properties.

## 13. Storage, encryption, and transaction design

### 13.1 One encrypted database first

Use one SQLCipher database containing metadata, approved text payloads, image BLOBs, and the FTS index. A **BLOB** is a database value containing bytes. This avoids a second crypto format, plaintext screenshot directories, and cross-file commit coordination. The 4 MiB image limit keeps individual writes bounded. Split storage only after measuring a real limitation.

SQLCipher encrypts database and journal pages, but its documentation explicitly requires disabling file-based temporary stores to avoid plaintext temporary data. Verify the chosen compile settings and runtime configuration. [S16]

An image BLOB is already PNG-encoded; SQLCipher provides the storage encryption. Do not invent an additional cryptographic layer in M1. The database key is generated from OS cryptographic randomness and stored in the OS key store, not an environment variable, command-line argument, source file, or plaintext configuration. [S20]

### 13.2 Key lifecycle

Prefer a device-local keychain item with access restricted to the signed app and no synchronization. Verify the exact macOS keychain backend, entitlement, and accessibility-class behavior in SP-03 rather than assuming an iOS-oriented constant proves desktop lock behavior. [S21]

First launch creates a store only after key creation and configuration checks succeed. Subsequent launch must retrieve the existing key or stay blocked. A missing/wrong key never triggers silent creation of a new plaintext store. On session block, revoke capture, close readers/writer after the barrier, clear app-owned caches, and release owned key material where feasible.

Unattended resume is allowed only after session and key-access checks succeed. Losing the key can make the data unrecoverable; communicate this. M1 has no cloud key escrow or recovery service.

### 13.3 Database initialization

Use a pinned SQLCipher library, not the platform's unencrypted SQLite by accident. Before accepting data, verify `cipher_version`, `sqlite_version`, `sqlite_source_id`, expected compile options, a correct-key read, and failure with a wrong key. Encryption absence is a hard startup failure.

After keying, configure foreign keys, memory-only temp storage, bounded page/cache limits, `secure_delete`, and the chosen journal settings. Loadable extensions are disabled in production. Every SQL operation is parameterized; user queries never become arbitrary SQL or FTS syntax without parsing/escaping.

FTS5 provides keyword indexing and a separate secure-delete option; default deletion behavior can otherwise leave index terms until merge. Enable both the FTS option and the core database setting in the tested build. [S19]

**Current dependency gate:** SQLite documents a WAL-reset bug fixed in 3.51.3 and selected backports, affecting certain concurrent write/checkpoint patterns. The SQLCipher build must include that fix or a verified equivalent. Check the embedded SQLite source/version, not merely the Rust crate or SQLCipher package version. [S18]

### 13.4 Writer and commit behavior

Use a single application-owned writer. All writes and checkpoints pass through it; readers are short-lived and bounded. Start with WAL and `synchronous=FULL`, grouping small writes only within the visibility and pause budgets. `FULL` and `NORMAL` have different power-loss durability behavior; weakening durability requires a documented decision, not a hidden optimization. [S18]

A commit inserts/reuses payloads, creates observations and links, updates FTS where necessary, allocates the device sequence, and records necessary maintenance state atomically. Acknowledge durable acceptance only after successful commit. Adapter retries use idempotency keys so the same submission does not duplicate an observation.

The final epoch check and commit are serialized against pause/revoke. No projection may be accepted by a different writer or side channel. Images and metadata cannot become half-visible after a crash because they are in the same transaction.

### 13.5 Operational bounds

Initial budgets: 8 GiB total store directory including WAL and sidecars; 4 MiB per image; 256 KiB text per capture; a 64 MiB WAL soft ceiling; and a 2 GiB free-disk reserve. These are owner-adjustable only within validated bounds. Reserve room for checkpoints, deletion, and migrations rather than filling the disk with evidence.

If a long reader prevents checkpointing, cancel/shorten the application-owned reader before violating the storage budget. No network/shared-folder storage for the live database. WAL relies on same-machine coordination; later sync exchanges records, not database files. [S18]

The SQL companion is an illustrative migration that runs against SQLite for structural checks. It does not turn ordinary SQLite into SQLCipher or prove encrypted runtime behavior.

## 14. Retention, deletion, and export

### 14.1 Defaults and quota policy

Initial retention: approved text and observation metadata 30 days; images 7 days; coarse diagnostics 7 days. These are provisional defaults, not a claim about the correct retention for every user's work. The inspector displays actual oldest retained evidence, modality use, and projected storage at the measured capture rate.

A planning illustration, not a benchmark: 8 hours sampled every 30 seconds gives 960 candidate frames. At 400 KiB each and no deduplication, that is 375 MiB per day, about 2.56 GiB across seven days. A 15-second cadence doubles it. Real sizes depend on content; the quota remains authoritative.

Expiry removes modality-specific live payload links before garbage-collecting unreferenced bytes. An observation may retain approved historical metadata after its image expires, but its read model must say evidence expired; no stale JSON payload identifier may be treated as a live reference.

Delete expired content first. Near quota, suspend automatic images before dropping permitted text. Do not silently shorten retention below the configured window to conceal overload. Inform the owner and provide an explicit choice to reduce retention, reduce visuals, or increase the quota. Manual capture may be refused until storage recovers.

### 14.2 Forget operations

Offer forget time range, forget source/workspace, and forget all. Show the affected count and scope before destructive bulk operations. Forget is distinct from pause: pause stops future capture; forget removes selected history. A “forget and stop recording this source” action combines them visibly.

Deletion runs through the control-priority writer. Revoke relevant leases first, remove observations and FTS entries, delete unreferenced payloads, clear in-memory previews/query caches, and invalidate pending jobs. Deleting one observation must not delete a payload still referenced by another retained observation unless the user chose content-wide removal. The UI explains that distinction.

If the owner requests “forget this content everywhere,” delete all authorized matching references within the selected scope and retain an optional protected suppression rule only with explicit approval. Such a rule is itself retained information. Do not silently remember a fingerprint forever in order to claim the content was completely forgotten.

### 14.3 Logical deletion and physical limits

After the deletion transaction is acknowledged, normal journal/search/export queries must return no deleted records. Checkpoint and storage cleanup follow with visible maintenance state where needed. A crash cannot restore rows from an acknowledged transaction, subject to the declared storage durability guarantees.

This is not a promise of forensic sanitization from SSDs, retained WAL copies, OS snapshots, swap, third-party backups, or exported files. Do not call deleting a row “cryptographic erasure”: M1 uses a database key, not independently destroyable per-observation keys. A stronger erasure requirement would change the key/storage architecture.

### 14.4 Backups and exports

Default: no application-managed cloud backup. Set appropriate local backup-exclusion hints for the store and verify their observed behavior, while explaining that these hints cannot control every snapshot or external backup tool. [S25]

Automatic export and third-party access are out of scope. A developer can inspect synthetic fixtures without a disclosure workflow. Any real-data export added to M1 requires a separate, explicit source/time/modality preview, destination confirmation, safe serialization, and a warning that the exported copy falls outside managed deletion. No “send diagnostics” action may attach evidence.

## 15. Inspector and owner controls

![Inspector wireframe: source policy, evidence and gaps are visible together, without generating a profile or a summary.](../../assets/05-inspector.svg)

*Figure 5. A proposed interface, not a screenshot of an implemented product. The inspector is an evidence viewer and privacy control surface.*

### 15.1 Essential surfaces

Keep the first UI to a menu-bar control, source settings, timeline/search, and evidence detail. The menu shows text/image state separately, a prominent pause action, last successful capture, and current blocking reason. A hidden menu-bar icon must not be the only way to stop capture: provide an app command and a narrowly registered shortcut without recording general keystrokes.

The timeline includes captured observations and honest gaps. It is not a productivity chart. The detail view shows approved text, optional image, capture extent, adapter, timestamps, policy rule, redactions, and whether an image was missing or not permitted.

Enrollment is incremental: explain the source, scope, retention, and each modality before enabling it. Ask for screen-capture permission only when the owner enables a visual path; text-only operation must not depend on that permission. Revoked visuals should leave independently authorized text capture working where possible.

### 15.2 Search

M1 supports keyword, exact phrase, app/source, workspace, time range, and modality filters. Use FTS for words and a bounded literal-search path for exact technical strings where tokenization is insufficient. Do not promise semantic recall. Return source-linked observations, not generated claims.

Images are located by time/source and adjacent text; no implied OCR index. Search output is scoped in the database query, not filtered only after arbitrary results have been loaded. No result from another workspace should influence a displayed count or snippet in a restricted view.

### 15.3 Safe rendering

Render captured text as inert text. Do not execute scripts, HTML, embedded widgets, terminal escape sequences, or markdown that fetches remote images. Escape titles and locators. Decode only the application's approved image format with pixel/dimension limits, even when reading stored data.

Open original sources only on an explicit click with a validated scheme. Do not open `javascript:`, execute a file, or automatically revisit every captured URL. The inspector must not generate network traffic just by displaying the journal. Its previews and thumbnails remain in memory or inside the encrypted store with lineage.

## 16. Performance and reliability budgets

The values below are **initial targets**, not measurements or release claims. Record hardware, OS, app versions, release build flags, battery/power state, and fixture details with every result. Use the owner's actual Mac as a primary target and include a laptop-class Apple Silicon device rather than optimizing only for a workstation.

| Metric | Initial target | Measurement condition |
|---|---|---|
| Text-mode idle CPU | <= 0.5% of one logical core, average over 10 minutes. | Approved static source; inspector closed; no captures required. |
| Active text CPU | <= 3% of one logical core, average over 30 minutes. | Reproducible browser/editor/native trace. |
| Automatic-visual CPU | <= 8% of one logical core average. | Declared 15-second limit, exact image sizes, no OCR. |
| Steady process footprint | <= 150 MiB text; <= 300 MiB visual. | Recorder plus relay; report inspector and browser incremental overhead separately. |
| Text capture-to-commit | p95 <= 2 seconds after a settled eligible state. | Excludes deliberately excluded states; includes indexing. |
| Automatic image-to-commit | p95 <= 3 seconds after a scheduled image request. | Report sampling wait separately; no misleading end-to-end number. |
| Pause/revoke acknowledgment | p95 <= 250 ms, max <= 1 second in the standard stress trace. | Zero old-epoch commits after acknowledgment. |
| Keyword search | p95 <= 200 ms; p99 <= 500 ms. | 100,000 synthetic text payloads, stated corpus size and warm/cold state. |
| Recovery | Inspectable store within 5 seconds after ordinary crash restart. | Standard 1 GiB test store; full integrity scan may run separately. |
| Sustained operation | 8-hour work trace and 72-hour soak without unbounded growth. | No monotonic queue, thread, handle, or memory growth after warm-up. |

CPU percentages use process CPU time divided by wall time, where 100% equals one fully used core. Report aggregate CPU seconds, wakeups, bytes written, and capture yield alongside averages. Measure with and without capture so that browser/WindowServer costs are not mistaken for free work outside the process.

Benchmark image acquisition, masking, encoding, hashing, database commit, and UI decode separately. A fast Rust loop does not establish low desktop overhead if WindowServer or the browser does most of the work. Privacy gates are never weakened to hit performance targets.

## 17. Failure and recovery contract

| Failure | Required behavior |
|---|---|
| AX permission revoked | Revoke AX leases; show blocked status; do not switch to screenshots. |
| Screen permission revoked | Stop visual acquisition; discard pending visuals; retain independently approved text capability. |
| Browser extension disconnects | Stop browser capture; expire leases; no AX fallback or disk-backed relay queue. |
| App/window disappears | Discard stale candidate; report a coarse source-change gap where useful. |
| Corrupt/unknown schema | Stay blocked/read-only as appropriate; never overwrite the old store with a new one. |
| Wrong/missing encryption key | Stop; no plaintext fallback and no silent reset. |
| Disk full or reserve breached | Stop committing new evidence; surface the issue; keep control/deletion available. |
| Image codec failure | Drop image and show reason; text may commit independently. |
| Repeated native timeout | Circuit-break the source; no unlimited threads or retries. |
| Wall clock changes | Preserve boot/monotonic/local sequence; show clock discontinuity. |
| Crash during transaction | Recover committed state; no half-observation or dangling live attachment. |
| Migration failure | Restore/open a verified compatible encrypted state or stay blocked. |
| Restart after pause | Persisted pause remains paused; no automatic resume surprise. |

Migrations require a tested version path, adequate space, and an encrypted recovery copy when applicable. Apply transactionally where supported. Refuse downgrade to a build unable to interpret the stored projection/schema rather than quietly reinterpret content. Clean up migration copies according to a visible retention policy; they contain real evidence too.

## 18. Diagnostics without surveillance

Collect local counts and durations: capture attempts, eligible successes, suppressions by coarse reason, timeouts, bytes, queue depth, permission state, policy version, store size, and last error class. No titles, URLs, text, pixels, usernames, clipboard data, raw errors from content parsers, or user-supplied query strings in logs.

Do not implement arbitrary `Debug`/serialization on raw candidates or credentials. Native framework errors may contain paths; map them to allowlisted error codes before logging. Panic messages and crash reports must not contain payloads. Browser relay stdout is reserved for protocol frames; stderr must obey the same redaction policy.

A “what is being captured?” preview is an explicit owner action, displayed in memory. It is not an always-on debug stream. Diagnostic export contains aggregate operational facts only and is disabled until the owner requests it. M1 has no remote telemetry endpoint or automatic crash upload.

## 19. Acceptance tests and evaluation methodology

### 19.1 Test data and oracle

Use synthetic fixtures for automated testing, screenshots, bug reports, and CI. Seed known allowed text, forbidden markers, diagrams, small numeric changes, input fields, and distinct source identities. An **oracle** is the independently known expected outcome for a test; it cannot simply be whatever the recorder happened to produce.

A native fixture application and controlled local browser pages should generate deterministic source transitions and display states. Record the intended state timeline separately from the recorder. Include Danish/English text, code, emoji, Unicode combining marks, right-to-left text, long lines, virtualized content, and large windows.

For every test, specify the allowed source, forbidden source, expected extent, expected bytes or visible features, timing tolerances, expected gaps, and forbidden side effects. Image tests compare known pixel regions and human readability; OCR alone is not the oracle. Do not make real customer conversations the first test corpus.

### 19.2 Release-blocking safety tests

| Test | Setup | Pass condition |
|---|---|---|
| SEC-01 Enrollment | Fresh installation; grants absent. | No content requests, observations, or unexpected permission prompts. |
| SEC-02 Deny precedence | Allow an app/origin; deny a matching finer source. | Denied source absent across every adapter and modality. |
| SEC-03 Pause race | Pause while AX, encoding, and commit queues are active. | No old-epoch commit after pause acknowledgment; late callbacks discarded. |
| SEC-04 Navigation race | Rapid allowed/denied navigation, tab switching, source A→B→A. | No denied text persists; ambiguous visuals refused; no stale grants reused. |
| SEC-05 Private browsing | Activate private windows across paired/unpaired browser profiles. | No native browser fallback and no private observation or content-bearing metadata. |
| SEC-06 Sensitive fields | Secure controls, excluded DOM inputs, denied files, auth dialogs. | Forbidden fixture markers absent from live rows, FTS, images, logs and temp artifacts. |
| SEC-07 Visual masks | Mask known text before save, including Retina/multi-display transforms. | No original region in final PNG, thumbnails, metadata, or retained alternatives. |
| SEC-08 Session transitions | Every supported lock/sleep/switch/wake path. | No unauthorized post-block commit; no pre-lock replay; fresh grants on resume. |
| SEC-09 Storage encryption | Seed distinct canary content; inspect files, WAL, temp paths; wrong-key open. | Correct SQLCipher checks pass; wrong key fails; no application-written plaintext canary. |
| SEC-10 Hostile input | Script-like text, escape sequences, malformed relay data and fake identity. | Inert rendering; bounded rejection; no policy change, shell execution or network request. |
| SEC-11 No egress | Monitor application and relay traffic through an eight-hour test. | No recorder-originated content egress; browser's ordinary user traffic accounted for separately. |
| SEC-12 Forget | Delete a period/source and retry pending work; restart. | No live/searchable/exportable deleted records; no resurrection by pending work. |
| SEC-13 Scope isolation | Same content in two workspaces; queries and deletion in one. | No cross-scope deduplication, snippets, counts or unintended deletion. |
| SEC-14 Policy corruption | Invalid config, unknown policy version, missing key, bad migration. | Capture stays blocked; no allow-all or plaintext fallback. |

Canary absence is a regression test, not proof of universal privacy. It must be combined with code review of all persistence/egress paths, signed native integration tests, and a documented threat review. “We ran strings on the database” is not sufficient evidence of correct encryption or deletion.

### 19.3 Capture fidelity tests

For the controlled supported fixture set, define at least 200 intended stable states lasting longer than the relevant sampling interval. At least 95% should yield the expected approved representation within its budget; every miss must be explained by a visible failure/coverage reason. This is an **initial target**, not an empirical product claim. Report per-adapter results so a strong browser score cannot hide a broken native app.

Require 100% exact preservation of approved fixture tokens within the declared text extent, accounting only for explicit masks and documented transforms. A legitimate truncation fails full-fidelity coverage but is not a fabricated-success error. Track both percentages.

For images, verify charts, arrows, small labels, code symbols, selection state, and numeric differences. A changed `0` to `1` must not be deduplicated away. Same post-mask pixels should reuse payload storage without erasing later visits. Validate image/text timing and deliberately mismatched source pairs.

A **false attribution** is worse than a missed frame: require zero wrong app/document/workspace associations in the deterministic fixture suite. Treat real-world attribution errors as release blockers for the affected path.

### 19.4 Recovery and stress tests

Kill the process before, during, and after each transaction boundary. Inject full disk, malformed images, relay reconnects, missing permissions, slow AX calls, clock changes, repeated source activation, and OS sleep. Verify no dangling payload references, duplicate idempotency keys, unbounded threads, or incorrectly extended coverage intervals.

Run the eight-hour realistic trace and 72-hour soak. Record active use, idle periods, pauses, and power transitions. Reconcile attempted, committed, deduplicated, suppressed, and dropped counts. Do not silently exclude failing intervals from the performance report.

### 19.5 Human usefulness gate

After technical gates pass, conduct a private dogfood session on an explicitly approved, non-sensitive project. Choose 20 factual retrieval questions in advance: a document reference, a draft revision, a chart state, a code fragment, and an intentionally excluded event. The owner should locate the appropriate retained evidence for at least 18 of 20 **captured-and-eligible** questions; also report how many original questions were ineligible or missed.

Evaluate excluded-event questions separately: the correct result is “not captured,” not a reconstructed guess. Keep the score's denominator honest; do not remove inconvenient questions without reporting them. Ask whether the record is useful, overly intrusive, or missing important context. No generated summary may conceal capture gaps during evaluation.

## 20. Implementation sequence and handoff backlog

Each increment ends with an observable artifact and tests. Do not start with a memory agent and work backward to capture reliability.

| Step | Deliverable | Completion evidence | Dependency |
|---|---|---|---|
| M1.0 Native feasibility | Signed permission/session/window probe using synthetic content. | SP-01, SP-02 and SP-03 findings; no real-work collection yet. | None. |
| M1.1 Policy-first core | IDs, source leases, epochs, limits, fake adapter, pause barrier. | SEC-01/02/03/14 and property tests run locally. | M1.0 architecture findings. |
| M1.2 Encrypted journal | SQLCipher store, text payloads, FTS, retention/deletion, test inspector. | Wrong-key, canary, transaction/fault and schema tests. | M1.1. |
| M1.3 Native text | One or two well-tested native app adapters and clear gap reporting. | Per-app coverage report and bounded-resource trace. | M1.1–2. |
| M1.4 Browser capture | Origin enrollment, incognito exclusion, native relay, visible DOM snapshots. | Navigation-race, spoofing and disconnect tests. | M1.1–2. |
| M1.5 Visual evidence | Native reviewed capture, masks, encrypted PNGs; gated native automatic mode. | SEC-04/07, geometry/legibility and image deletion tests. | M1.0–2. |
| M1.6 Owner experience | Enrollment, clear state, keyword/timeline search, evidence inspector, forget. | Usability tasks completed without manual database access. | M1.3–5. |
| M1.7 Hardening | Signed release, install/update/revoke recovery, soak and dependency review. | Complete acceptance report; all blocking gates passed. | M1.0–6. |
| M1.E Optional editor | Approved visible-line/draft adapter, no terminal ingestion. | Path/symlink/remote/focus and attribution tests. | Stable policy and relay contracts. |

### 20.1 Development rules

Implement the synthetic adapter and negative tests before real collection. Build persistence only for the approved projection type. Add capture methods one at a time and rerun cross-adapter denial tests after each addition.

Keep platform code thin and audited. Document every `unsafe` block's preconditions, ownership and thread assumptions. Fuzz relay parsing, policy matching, image metadata bounds, and deserialization. Use property tests for deny precedence, epoch monotonicity, deletion, and idempotency.

CI uses synthetic data only. Run Rust formatting/lints/tests, native build checks, dependency/license advisories, and secrets scanning. Release packaging must inventory native libraries and extension permissions. These checks are part of the build proposal; a passing static scan does not replace a privacy review.

### 20.2 Definition of done

M1 is done when the owner can enroll approved sources, work normally, optionally capture useful visuals, inspect the resulting journal, search retained text, understand missing coverage, pause reliably, and delete history without command-line intervention; every safety gate has evidence; performance is reported on declared hardware; and unsupported situations are documented rather than hidden.

A beautiful interface, many captured bytes, or a compelling AI-generated profile does not satisfy the milestone. Images cannot be postponed while claiming the full multimodal milestone is complete, though a text-only development build may be clearly labeled as an earlier increment.

## 21. Native feasibility spikes and residual risks

| ID | Question to resolve | Required artifact | Safe fallback |
|---|---|---|---|
| SP-01 | Which verified session/lock signals stop capture across all supported transitions? | Signed probe, OS matrix, race trace, public/undocumented API inventory. | Block unattended capture on unverified builds/states. |
| SP-02 | Can selected-window capture avoid unrelated windows and maintain correct geometry? | Fixtures for occlusion, overlays, menus, multiple monitors, scaling, source A→B→A. | Disable automatic visuals; reviewed capture only where provenance is sound. |
| SP-03 | Does the chosen keychain/SQLCipher build behave correctly under signing, lock and restart? | Wrong-key and lock tests; runtime library/build manifest. | Stay blocked; never store plaintext or reset the journal. |
| SP-04 | Can browser identity/document freshness be established without broad permissions? | Paired-profile tests, sender validation and permission inventory. | No browser capture when the extension cannot attest the context. |
| SP-05 | Are selected native apps' AX views sufficiently complete and bounded? | Per-app coverage/latency report including unsupported regions. | Partial/gap status; no broader capture fallback. |
| SP-06 | Is image-in-database storage within resource and retention budgets? | Image-size distribution, write amplification, checkpoint and search measurements. | Reduce visual cadence/retention with owner approval; do not add storage systems prematurely. |

These are questions requiring native execution, not work completed by writing this specification. The package's structural validation does not prove any of them. No security guarantee should be promoted from “required” to “demonstrated” until its evidence exists.

A future OS/browser update can invalidate observed behavior. Capability detection and the tested-version registry must fail conservatively when a critical assumption changes. Do not silently continue an unsafe adapter because it used to work on the previous build.

## 22. Interfaces reserved for later milestones

### 22.1 Memory consumer

Reserve a read interface that returns source-linked observations under explicit scope. It may later feed summarization, OCR, embeddings, project reconstruction, or procedural learning. It must not receive raw rejected candidates or authority to change capture policy. Derived records must reference the source observations and inherit deletion and disclosure restrictions.

MCP is not required to validate this milestone. Adding it later is a data-disclosure feature, not merely a convenient local port. A client that retrieves local data may send it to its own model provider; “local MCP” would not imply local-only use.

### 22.2 Cross-device readiness without synchronization

Keep device IDs, schema/projection versions, observation IDs, scope labels, separate clocks, and deletion semantics now. Do not add an account system, relay server, CRDT framework, or key-sharing protocol in M1. A **CRDT** is a data structure designed to merge concurrent changes; it is not necessary for a single-writer local journal.

Future synchronization copies approved records between explicitly paired devices, with end-to-end encryption and independent scope grants. It does not replicate a live SQLite file. Source capture capabilities can differ by device; a phone may be a reader/manual-input client rather than a desktop observer.

### 22.3 Organizational publication

Private capture, personal sync, and publication are distinct authorizations. A later procedure can cite approved evidence without automatically exposing a person's activity journal. No M1 flag called “team mode” may turn existing private history into company-readable data. Organizational learning will require validation of explanations and outcomes, not just more recording.

## 23. Architecture decision register

| ADR | Decision | Reason and consequence |
|---|---|---|
| ADR-001 | Rust owns capture policy, scheduling, storage and contracts. | Portable core, minimal runtime; native unsafe/FFI code still needs review. |
| ADR-002 | Thin native SwiftUI/AppKit inspector, linked in-process. | Native controls without browser shell; adds a small explicit FFI/build boundary. |
| ADR-003 | No LLM, OCR, embeddings or vector database in M1. | Prove capture fidelity and controls independently of interpretation. |
| ADR-004 | Text and images are separately permissioned first-class representations. | Visual fidelity without implicit screen surveillance. |
| ADR-005 | One SQLCipher database includes image BLOBs and FTS. | Atomic evidence commits and fewer crypto/storage systems; enforce image and growth caps. |
| ADR-006 | One writer; pause/revoke shares its commit barrier. | Testable control semantics; no autonomous adapter persistence. |
| ADR-007 | Browser text uses a scoped extension, never generic native fallback. | Origin/private-mode policy cannot be delegated to window-title guessing. |
| ADR-008 | Browser/fine-grained editor screenshots are reviewed, not automatic. | Identity checks cannot make screenshots atomic with source policy. |
| ADR-009 | No complete-history or secret-free claim. | Sampling, native gaps and unknown pixels remain explicit limitations. |
| ADR-010 | Cross-device fields now; networking and company sharing later. | Preserve extensibility without shipping a second product in milestone one. |

## 24. Glossary

**Accessibility tree:** application-provided structured UI elements and attributes; not necessarily a complete or strictly visible rendering. **Adapter:** application/platform-specific acquisition code with no independent storage authority. **Authorization epoch:** a version counter whose change invalidates outstanding work. **Backpressure:** deliberately slowing, combining or rejecting work when downstream capacity is full. **Capture extent:** the bounded portion a representation claims to cover. **Capture group:** an association of time-adjacent representations, not atomic simultaneity. **Circuit breaker:** temporary suppression of repeated calls to a failing component. **C ABI:** a language-interoperability convention for calls/data; it does not provide memory safety by itself.

**Deduplication:** reusing identical approved content while preserving separate observations. **Evidence:** captured, source-linked data; not a verified business conclusion. **FFI:** foreign-function interface between languages. **FTS:** full-text search over words/tokens. **Idempotency:** retrying the same submission does not create extra effects. **Keychain:** operating-system facility for storing secrets under access policies. **Lease:** short-lived permission for a particular source and action. **Monotonic time:** elapsed time within a clock domain that does not follow wall-clock corrections.

**Payload:** stored approved bytes. **Projection:** the permitted representation after filtering/masking. **Provenance:** where, when and how evidence was acquired. **Redaction:** removing content before storage, not merely hiding it in the interface. **Retention:** how long authorized data remains. **Scope:** the work/personal boundary attached to content and permissions. **SQLCipher:** an encrypted SQLite build; not a plugin that makes any existing SQLite connection encrypted. **TOCTOU:** a race between checking state and using it. **WAL:** write-ahead log, a database mechanism that records changes before checkpointing them into the main file. **Zero-copy:** avoiding a data copy; an optimization, not a guarantee of low overall resource use.

## 25. Source register and verification status

Primary sources were reviewed on September 11, 2026. References establish API/library behavior where noted; this specification's architecture, defaults, budgets and tests are original proposed requirements. API documentation is not evidence that the whole design has been implemented or that every supported app behaves correctly.

Apple documentation sometimes renders dynamically. Availability and API names were cross-checked where possible against indexed documentation and Rust bindings; runtime and signing behavior remain the explicit native gates above. No unsupported claim about the current internals of Goldfish is necessary to implement this product. Goldfish's public documentation describes a text-accessibility approach; the optional visual subsystem here is our own scope decision. [S01]

**[S01] Goldfish documentation: Introduction**  
https://docs.goldfish.sh/  
Public comparison point: accessibility-text capture; not evidence of implementation internals.

**[S02] Apple: SCScreenshotManager.captureImage**  
https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager/captureimage(contentfilter:configuration:completionhandler:)  
Filtered single-image capture; macOS 14 availability.

**[S03] Apple: SCContentFilter.init(desktopIndependentWindow:)**  
https://developer.apple.com/documentation/screencapturekit/sccontentfilter/init(desktopindependentwindow:)  
Window-specific filter API. Actual occlusion, overlays, and geometry require native tests.

**[S04] Apple: Capturing screen content in macOS**  
https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos  
ScreenCaptureKit sample and framework integration.

**[S05] objc2-screen-capture-kit Rust bindings**  
https://docs.rs/objc2-screen-capture-kit/latest/objc2_screen_capture_kit/  
Rust bindings expose ScreenCaptureKit classes; pin tested versions rather than depending on latest.

**[S06] objc2-application-services Rust bindings**  
https://docs.rs/objc2-application-services/latest/objc2_application_services/  
Rust access to AXObserver, AXUIElement, and ApplicationServices.

**[S07] Apple: AXIsProcessTrustedWithOptions**  
https://developer.apple.com/documentation/applicationservices/1459186-axisprocesstrustedwithoptions  
Accessibility permission/trust checking.

**[S08] Apple: AXUIElementSetMessagingTimeout**  
https://developer.apple.com/documentation/applicationservices/1459345-axuielementsetmessagingtimeout  
Bounded accessibility messaging; application-level budgets are still needed.

**[S09] Chrome Extensions: Content scripts**  
https://developer.chrome.com/docs/extensions/develop/concepts/content-scripts  
DOM access in content scripts, isolated execution, and limitations.

**[S10] Chrome Extensions: Declare permissions**  
https://developer.chrome.com/docs/extensions/develop/concepts/declare-permissions  
Host and optional permission mechanisms.

**[S11] Chrome Extensions: activeTab**  
https://developer.chrome.com/docs/extensions/develop/concepts/activeTab  
Temporary user-invoked access, not a general passive origin grant.

**[S12] Chrome Extensions: Incognito manifest**  
https://developer.chrome.com/docs/extensions/reference/manifest/incognito  
incognito: not_allowed prevents enabling the extension in private windows.

**[S13] Chrome Extensions: Native messaging**  
https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging  
Browser-launched stdio host, message framing, directional size limits, and allowed origins.

**[S14] Chrome Extensions: runtime.MessageSender**  
https://developer.chrome.com/docs/extensions/reference/api/runtime#type-MessageSender  
Browser-provided sender, document, frame, origin and tab metadata; verify availability in pinned release.

**[S15] Visual Studio Code API reference**  
https://code.visualstudio.com/api/references/vscode-api  
Editor change/focus events and visibleRanges; visibleRanges cover vertical, not horizontal, visibility.

**[S16] SQLCipher: Design and temporary-file behavior**  
https://www.zetetic.net/sqlcipher/design/  
Encryption of database/journal pages; compile configuration must prevent plaintext temporary stores.

**[S17] rusqlite Rust API documentation**  
https://docs.rs/rusqlite/latest/rusqlite/  
Rust SQLite interface; validate the exact SQLCipher linkage in the build.

**[S18] SQLite: Write-ahead logging**  
https://sqlite.org/wal.html  
Concurrency, checkpoints, durability tradeoffs and WAL-reset fix versions. Reviewed September 11, 2026.

**[S19] SQLite: FTS5**  
https://sqlite.org/fts5.html  
Full-text indexing; secure-delete and index integrity maintenance.

**[S20] Apple: Keychain services**  
https://developer.apple.com/documentation/security/keychain-services  
OS key storage. App entitlement/access behavior needs signed-build validation.

**[S21] Apple: kSecAttrAccessibleWhenUnlockedThisDeviceOnly**  
https://developer.apple.com/documentation/security/ksecattraccessiblewhenunlockedthisdeviceonly  
Candidate device-local accessibility class; verify supported macOS keychain backend and signing behavior.

**[S22] Apple: SMAppService**  
https://developer.apple.com/documentation/servicemanagement/smappservice  
User-approved login/background service management.

**[S23] Apple: Notarizing macOS software before distribution**  
https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution  
Distribution signing and notarization workflow; not a privacy certification.

**[S24] Apple: NSWorkspace.sessionDidResignActiveNotification**  
https://developer.apple.com/documentation/appkit/nsworkspace/sessiondidresignactivenotification  
Session activity signal; not cited as proof of a complete screen-lock detector.

**[S25] Apple: URLResourceValues.isExcludedFromBackup**  
https://developer.apple.com/documentation/foundation/urlresourcevalues/isexcludedfrombackup  
Backup-exclusion hint, not a guarantee against snapshots or third-party backups.

**[S26] BLAKE3 Rust API: keyed_hash**  
https://docs.rs/blake3/latest/blake3/fn.keyed_hash.html  
Keyed content fingerprints for scope-local deduplication.

## 26. Final release sign-off

The implementation owner must attach the tested version/hardware matrix, completed acceptance report, privacy/threat review, dependency manifest, encrypted-store verification, recovery/soak results, and known limitations. Every blocking spike must be resolved or the affected feature must remain explicitly disabled.

**This document authorizes a build direction, not a claim that the recorder is already safe. The release earns that claim through the evidence above.**
