# FAT-28 spike: ScreenCaptureKit, signing and TCC

What the native app (FAT-32, FAT-33) and Appshots (FAT-29) can rely on, measured on one Mac on
2026-12-06. Every claim below is marked **measured** (run here, output seen), **SDK** (stated in
the macOS 27.2 SDK headers) or **not measured** (needs a person at an unlocked screen). Nothing
here recorded a window of any other app, and nothing asked for a permission.

| | |
| --- | --- |
| macOS | 27.2.1 (26B131), arm64 |
| Xcode | 27.2 (27B52), SDK MacOSX27.2 |
| Swift | 6.4.2 (swiftlang-6.4.2.1.9), language mode 6 |
| XcodeGen | 2.49.0 |
| Screen during the run | **locked** (`CGSSessionScreenIsLocked`), which shaped two results below |

## 1. The API, as Swift 6 sees it

**Measured.** `Sources/CaptureSpike/ScreenCapture.swift` builds with zero diagnostics in Swift 6
mode (`swift build`, and `xcodebuild` with warnings as errors). Each signature below was also
bound to an explicitly typed constant and type-checked with `swiftc -typecheck -swift-version 6`,
so it is exact:

```swift
CGPreflightScreenCaptureAccess: () -> Bool
CGRequestScreenCaptureAccess:   () -> Bool
SCContentFilter.init(desktopIndependentWindow:): (SCWindow) -> SCContentFilter
SCShareableContent.current:        SCShareableContent   // async throws getter
SCShareableContent.currentProcess: SCShareableContent   // async throws getter, macOS 14.4
SCScreenshotManager.captureImage(contentFilter:configuration:):
    (SCContentFilter, SCStreamConfiguration) async throws -> CGImage
SCScreenshotManager.captureImage(contentFilter:configuration:completionHandler:):
    (SCContentFilter, SCStreamConfiguration, (@Sendable (CGImage?, (any Error)?) -> Void)?) -> Void
SCScreenshotManager.captureImage(in:): (CGRect) async throws -> CGImage
SCScreenshotManager.captureScreenshot(contentFilter:configuration:):   // macOS 26
    (SCContentFilter, SCScreenshotConfiguration) async throws -> SCScreenshotOutput
SCScreenshotManager.captureScreenshot(rect:configuration:):            // macOS 26
    (CGRect, SCScreenshotConfiguration) async throws -> SCScreenshotOutput
SCContentSharingPicker.shared: SCContentSharingPicker
    .present(): () -> Void
    .present(using:): (SCShareableContentStyle) -> Void
    .add(_:): (any SCContentSharingPickerObserver) -> Void
    .isActive: Bool        .isAvailable: Bool  // macOS 27
    .maximumStreamCount: Int?
    .defaultConfiguration: SCContentSharingPickerConfiguration   // a Swift struct
```

Sendable: `CGImage`, `SCScreenshotConfiguration`. **Not** Sendable: `SCContentFilter`, `SCWindow`,
`SCShareableContent`, `SCStreamConfiguration`, `SCContentSharingPicker`.

What that means for code: the filter the picker hands to
`contentSharingPicker(_:didUpdateWith:for:)` cannot be sent to another task. `WindowPicker` takes
the still inside that callback with the completion-handler `captureImage` and resumes a
continuation with the `CGImage`, which is Sendable. No `@unchecked Sendable`, no
`@preconcurrency import`. `CGWindowListCreateImage` does not compile: "unavailable in macOS:
Please use ScreenCaptureKit instead".

## 2. Signing

**Measured**, read-only (`security find-identity -p codesigning`): this Mac has a `fatfish`
identity. It is listed under "Matching identities" as `CSSMERR_TP_NOT_TRUSTED` and is absent from
"Valid identities only". It is self-signed, `CN=fatfish`, valid 2026-10-11 to 2036-10-08. Signing
with it works anyway and raised no keychain prompt; `build.sh` finds it the way
`scripts/build-app.sh` does (a grep for `"fatfish"`).

| | ad-hoc (`-`) | `fatfish` certificate |
| --- | --- | --- |
| `codesign` flags | `adhoc,runtime` | `runtime`, `Authority=fatfish` |
| Designated requirement | `cdhash H"…"` | `identifier "org.fatfish.glass-gallery" and certificate leaf = H"…"` |
| `codesign --verify --strict` | passes | passes |
| Launches under hardened runtime | yes | yes |
| `spctl --assess` | not asked | `rejected` (no Developer ID; only matters once a file is quarantined) |

TCC stores a grant against the designated requirement. So:

- **Ad-hoc:** the requirement is the hash of the code. Any change to the binary is a new client,
  and a standing grant (Screen Recording, Accessibility) does not carry over. Two builds of this
  app from different sources had different code directories (64 and 67 code slots).
- **`fatfish` certificate:** the requirement names the bundle identifier and the certificate, not
  the code. A rebuild satisfies the same requirement. A new certificate (another Mac, or after
  2036) is a new client.

**Not measured:** that a Screen Recording grant actually survives a `fatfish`-signed rebuild. The
requirement says it should, and `scripts/build-app.sh` relies on the same thing for
Accessibility, but no grant was given during this spike.

## 3. TCC, without prompting

**Measured** with `GlassGallery --spike-report <file>`, which only reads
`CGPreflightScreenCaptureAccess()` and `SCContentSharingPicker.shared`:

| How it was started | Signature | Screen Recording granted | Picker available | Prompt |
| --- | --- | --- | --- | --- |
| Executable run from a shell | ad-hoc | **true** | true | none |
| Executable run from a shell | `fatfish` | **true** | true | none |
| `open -n GlassGallery.app` | ad-hoc | **false** | true | none |
| `open -n GlassGallery.app` | `fatfish` | **false** | true | none |

The shell rows are `true` because a child process answers for its responsible process: here the
app that hosts the shell, which holds a grant of its own. Started by LaunchServices the gallery
answers for itself, and it has never been granted anything.

**This is the finding that matters most.** A capture made by the `fatfish` CLI, or by anything a
terminal or an agent starts, runs on that host's consent, not fatfish's. Screen capture has to
live in the app, started by LaunchServices under its own identifier, or consent is not the
person's decision about fatfish.

`SCShareableContent.currentProcess` (**SDK**: lists what the process may capture "without user
consent via TCC") returned this process's own window plus redacted `Menubar` and `Wallpaper`
entries, with no prompt. **Measured** only from a shell, where the grant was already `true`.

`SCScreenshotManager.captureImage` of that own window failed every time with
`SCStreamErrorDomain -3811` (`SCStreamErrorInternalError`, "Failed to start stream due to
audio/video capture failure"). The filter's `contentRect` and `pointPixelScale` were sane and the
window's `occlusionState` was not visible: the screen was locked. So `-3811` is what a capture
returns on a locked screen, and it is not `-3801` (`SCStreamErrorUserDeclined`).

## 4. What was not measured, and how to measure it

All three need a person at an unlocked screen. None was run.

1. **Does the system picker work with no Screen Recording grant?** Run
   `open -n build/GlassGallery.app --stdout /tmp/fat28-pick.log --args --spike-pick` on a build
   that has no grant, and pick a synthetic window. It writes the still's size and the grant
   before and after, stores no image, and gives up after 60 s. Expected from the SDK's design:
   the still arrives and the grant stays `false`.
2. **Does an own-window still need the grant?** Unlock, then
   `open -n build/GlassGallery.app --env FATFISH_GALLERY_SNAPSHOT=/tmp/fat28 --stdout /tmp/fat28.log`.
   Lines ending `window-server` mean it does not.
3. **The recurring re-authorization.** macOS 15 began asking again, on a schedule, when an app
   with a standing grant captures outside the system picker. Its interval on 27.2 is not in the
   SDK and was not observed here. Treat it as unknown until someone sees it.

## 5. Which capture shows Liquid Glass

**Measured** on a scratch window (text under a `.glassEffect` capsule) and on the gallery:

| Method | Glass | Native toolbar | Works on a locked screen |
| --- | --- | --- | --- |
| ScreenCaptureKit own-window still | not seen (see section 3) | whole window, by construction | no, `-3811` |
| SwiftUI `ImageRenderer` | **yes, with lensing**: text under the capsule is refracted at its rim | no, and no `ScrollView` content | yes |
| `NSView.cacheDisplay(in:to:)` | **no**: labels only, and in the gallery window the whole content came out blank | partly: its glass parts are missing | yes |
| `CARenderer` over the window's layer | a blurred, darkened material, no lensing | not tried | yes |

The earlier assumption that `ImageRenderer` flattens glass is wrong on 27.2: it draws the
refraction. What it cannot draw is anything AppKit owns. So `FATFISH_GALLERY_SNAPSHOT` tries the
window server first and says so per file; when that is refused it draws the content with
`ImageRenderer` and says that instead. `.buttonStyle(.glassProminent)` comes out as a flat tinted
button under `ImageRenderer`; whether the window server draws it differently is not measured.

The PNGs from this run are all `image-renderer`: the HUD and the companion in real glass over
the three backdrops, the timeline flat, **no toolbar and no search field**. The toolbar has
only been seen through `cacheDisplay`, without its glass.

## 6. For FAT-29 and FAT-32/33

- **Capture in the app, never in a child of a terminal.** Section 3.
- **Default to the system picker.** The person chooses the window in system UI each time, which
  is capture staying off until they say go, and it is the path that should need no standing
  grant (section 4.1 confirms or refutes).
- **An instant appshot of the front window needs a standing grant.** That means
  `SCShareableContent.current`, a `fatfish`-signed build so the grant outlives a rebuild, and the
  recurring re-authorization. Make it opt-in. Ask with `CGRequestScreenCaptureAccess()` only
  from a click, show `FishState.attention` while `CGPreflightScreenCaptureAccess()` is false,
  and return `CaptureOutcome.permissionNeeded` instead of capturing.
- **An ad-hoc release build loses standing grants on every update.** Shipping without the Apple
  developer program therefore needs one long-lived signing certificate for releases, or the
  picker path only.
- **Whether a picked filter can be reused** for a second still of the same window, without
  presenting the picker again, is not measured. `WindowPicker` does not keep it.
- **Treat `-3811` as "not now"**, not as a refusal: the screen was locked.
