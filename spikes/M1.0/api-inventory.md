# SP-01/02/03 API inventory

Reviewed against the installed macOS 26.5 SDK headers and primary documentation on 2026-09-14. API existence is distinct from measured behavior on macOS 27.0 (26A428).

| API / signal | Classification | Probe use | Limit / gate |
|---|---|---|---|
| `NSWorkspace.sessionDidResignActiveNotification` / `sessionDidBecomeActiveNotification` | Public AppKit | Increment Rust epoch and stay blocked | Session activity is not an exhaustive lock detector. |
| `NSWorkspace.willSleepNotification` / `didWakeNotification` | Public AppKit | Increment epoch, including wake | Delivery latency and closed-lid behavior unverified. |
| `NSWorkspace.screensDidSleepNotification` / `screensDidWakeNotification` | Public AppKit | Increment epoch | Display state is not proof of login/session lock. |
| `CGSessionCopyCurrentDictionary`, `kCGSessionOnConsoleKey`, `kCGSessionLoginDoneKey` | Public CoreGraphics | Preflight booleans only | No documented complete lock determination; unavailable => unverified. No user/name fields emitted. |
| `CGPreflightScreenCaptureAccess` | Public CoreGraphics | Boolean preflight/poll, no prompt | Revocation timing unverified; does not authorize a product source. |
| `AXIsProcessTrusted` | Public ApplicationServices | Boolean only | No AX content read or prompt. |
| `com.apple.screenIsLocked`, `com.apple.screenIsUnlocked` distributed notifications | Undocumented candidates; **not subscribed** | None | Must never be the sole basis for a lock guarantee. Names/delivery may change. |
| `CGSSessionScreenIsLocked`, private CGS/SkyLight entry points | Undocumented/private candidates; **not queried/linked** | None | No private API fallback. |
| `IORegistryEntryCreateCFProperty` on the IORegistry root, `IOConsoleLocked` | Public IOKit call; undocumented key. Added later (BRA-71), not part of the 2026-09-14 review | Owner deny hint only (`consoleLockHint`): owner operations proceed only when it reads Boolean `false`; `true`, missing or non-Boolean blocks | Not a universal or immediate lock detector; `false` never resumes a blocked panel or authorizes capture. |
| `SCShareableContent` | Public ScreenCaptureKit | Transient metadata, filter by own retained window + PID | Foreign metadata is neither logged nor persisted. |
| `SCContentFilter(desktopIndependentWindow:)` | Public ScreenCaptureKit | Filter exactly one synthetic window | Occlusion/child/overlay behavior requires native fixture results. |
| `SCScreenshotManager.captureImage(contentFilter:configuration:)` | Public; macOS 14+ | Single frame in memory | No rectangle/display fallback. |
| `pointPixelScale`, `contentRect`, `ignoreShadowsSingleWindow` | Public; macOS 14+ | Explicit native pixel geometry | Mixed/fractional/unknown transforms reject. |
| `includeChildWindows` | Public; macOS 14.2+ | Explicitly false where available | 14.0/14.1 default behavior remains untested. |
| `SecRandomCopyBytes` | Public Security | Generate 32-byte synthetic key for explicit create | Not executed in this run. |
| `SecItemAdd`, `SecItemCopyMatching` | Public Security | Dedicated synthetic Data Protection item | No update/delete/reset/login fallback. |
| `kSecUseDataProtectionKeychain`, `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`, `kSecAttrSynchronizable` | Public Security | Candidate backend, device local, sync false | Signed access-group/accessibility behavior not verified. |
| `LAContext.interactionNotAllowed`, `kSecUseAuthenticationContext` | Public LocalAuthentication/Security | Forbid interactive key reads | Error means blocked; never request credentials. |
| SQLite C ABI + `sqlite3_key` | Public SQLCipher API | Probe-only dynamic adapter | Pinned artifact and runtime checks required before any disk DB. |

Sources: [AppKit session notification](https://developer.apple.com/documentation/appkit/nsworkspace/sessiondidresignactivenotification), [ScreenCaptureKit window filter](https://developer.apple.com/documentation/screencapturekit/sccontentfilter/init(desktopindependentwindow:)), [screenshot manager](https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager), [Data Protection Keychain](https://developer.apple.com/documentation/security/ksecusedataprotectionkeychain), [SQLCipher 4.19.0 release](https://www.zetetic.net/blog/2026/09/08/sqlcipher-4.19.0-release/), [SQLite WAL-reset bug](https://www.sqlite.org/wal.html#walresetbug).

Apple's web pages required JavaScript here; signatures/availability were verified against `AppKit.framework/Headers/NSWorkspace.h`, `ScreenCaptureKit.framework/Headers/SCStream.h`, `SCScreenshotManager.h`, and `Security.framework/Headers/SecItem.h` in the installed SDK. The compiler also verified the used APIs. The undocumented names above are inventory entries, not verified signals.

**Superseded:** SecItem update/delete are the probe commands `keychain-delete-fixture` and `keychain-cross`; signed access-group behavior is recorded in [the signed harness](../../acceptance/sp03-macos-signed-harness.md). The 2026-09-14 review above is unchanged. Physical isolation stays NOT_RUN.
