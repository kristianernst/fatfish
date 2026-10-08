import AppKit
import ScreenCaptureKit
import Security
import LocalAuthentication
import IOKit

// Probe-only native boundary. All AppKit/ScreenCaptureKit objects stay on main.
// Rust receives synchronous integers or borrowed buffers; no native pointers
// survive a Rust call. No real-work capture mode; OwnerPanel (Owner.swift) is the journal UI.
final class Output {
    static func emit(_ fields: [String: Any]) {
        var fields = fields
        fields["capture_enabled"] = false
        fields["release_approved"] = false
        guard let data = try? JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys]),
              let line = String(data: data, encoding: .utf8) else { return }
        print(line)
        fflush(stdout)
    }
    static func blocked(_ reason: String) {
        emit(["status": "BLOCKED", "reason": reason])
    }
}

@MainActor
final class SessionSignals {
    static var tokens: [NSObjectProtocol] = []
    static var permission = CGPreflightScreenCaptureAccess()

    static func guiAvailable() -> Bool {
        guard let session = CGSessionCopyCurrentDictionary() as? [String: Any] else { return false }
        return session[kCGSessionOnConsoleKey as String] as? Bool == true
            && session[kCGSessionLoginDoneKey as String] as? Bool == true
    }

    // An undocumented deny hint, not proof that capture is safe when false.
    static func consoleLockHint() -> Bool? {
        let root = IORegistryGetRootEntry(kIOMainPortDefault)
        guard root != 0 else { return nil }
        defer { IOObjectRelease(root) }
        guard let value = IORegistryEntryCreateCFProperty(
            root, "IOConsoleLocked" as CFString, kCFAllocatorDefault, 0)?.takeRetainedValue(),
              CFGetTypeID(value) == CFBooleanGetTypeID() else { return nil }
        return (value as! NSNumber).boolValue
    }

    static func ownerSessionNotDenied() -> Bool {
        // Only for manually invoked synthetic owner operations, not capture authority.
        guiAvailable() && consoleLockHint() == false
    }

    @discardableResult
    static func signal(_ code: UInt32) -> UInt64 {
        let epoch = ff_session_event(code)
        OwnerPanel.shared?.sessionChanged()
        return epoch
    }

    static func install() {
        signal(0)
        let names: [(Notification.Name, UInt32)] = [
            (NSWorkspace.sessionDidResignActiveNotification, 1),
            (NSWorkspace.sessionDidBecomeActiveNotification, 2),
            (NSWorkspace.willSleepNotification, 3),
            (NSWorkspace.didWakeNotification, 4),
            (NSWorkspace.screensDidSleepNotification, 5),
            (NSWorkspace.screensDidWakeNotification, 6),
            (NSWorkspace.willPowerOffNotification, 11)
        ]
        for (name, code) in names {
            tokens.append(NSWorkspace.shared.notificationCenter.addObserver(
                forName: name, object: nil, queue: .main
            ) { _ in
                MainActor.assumeIsolated {
                    let staleEpoch = ff_epoch()
                    let newEpoch = signal(code)
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
                        Output.emit(["spike": "SP-01", "kind": "synthetic_late_callback",
                                     "ticket_epoch": staleEpoch, "block_epoch": newEpoch,
                                     "discarded": staleEpoch != ff_epoch()])
                    }
                }
            })
        }
        // Neither polling nor event delivery establishes immediate lock coverage.
        let timer = Timer(timeInterval: 0.5, repeats: true) { _ in
            MainActor.assumeIsolated {
                let current = CGPreflightScreenCaptureAccess()
                if current != permission { permission = current; signal(7) }
                _ = OwnerPanel.shared?.checkSession()
            }
        }
        RunLoop.main.add(timer, forMode: .common)
    }

    static func preflight() {
        let session = CGSessionCopyCurrentDictionary() as? [String: Any]
        Output.emit(["kind": "preflight", "os": ProcessInfo.processInfo.operatingSystemVersionString,
                     "screen_capture_permission": CGPreflightScreenCaptureAccess(),
                     "accessibility_permission": AXIsProcessTrusted(),
                     "on_console": session?[kCGSessionOnConsoleKey as String] as? Bool ?? false,
                     "login_done": session?[kCGSessionLoginDoneKey as String] as? Bool ?? false,
                     "lock_state": "unverified", "supported_build": false,
                     "permission_prompt_requested": false])
    }
}

final class KeychainProbe {
    // Data Protection Keychain (kSecUseDataProtectionKeychain), not the file-based
    // login keychain. Device-local WhenUnlockedThisDeviceOnly, sync false, private
    // application-identifier group. No login-keychain fallback or silent replace.
    static let account = "fixture-key-v1"
    static let fatfishService = "org.fatfish.m1.sp03.synthetic"
    static let isolationService = "org.fatfish.m1.sp03.isolation"

    static func query(service: String? = nil, group: String? = nil) -> [String: Any]? {
        guard let group = group ?? accessGroup() else { return nil }
        var attributes: [String: Any] = [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: service ?? ownService(),
         kSecAttrAccount as String: account,
         kSecUseDataProtectionKeychain as String: true,
         kSecAttrSynchronizable as String: false]
        attributes[kSecAttrAccessGroup as String] = group
        let context = LAContext()
        context.interactionNotAllowed = true
        attributes[kSecUseAuthenticationContext as String] = context
        return attributes
    }

    static func signedApplicationIdentifier() -> String? {
        var code: SecCode?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code else { return nil }
        var staticCode: SecStaticCode?
        guard SecCodeCopyStaticCode(code, [], &staticCode) == errSecSuccess,
              let staticCode else { return nil }
        var information: CFDictionary?
        guard SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation),
                                           &information) == errSecSuccess,
              let fields = information as? [String: Any],
              let entitlements = fields[kSecCodeInfoEntitlementsDict as String] as? [String: Any],
              let identifier = entitlements["com.apple.application-identifier"] as? String else { return nil }
        return identifier
    }

    static func isIsolation() -> Bool {
        signedApplicationIdentifier()?.hasSuffix(".org.fatfish.m1.isolation") == true
    }

    static func ownService() -> String {
        isIsolation() ? isolationService : fatfishService
    }

    static func accessGroup() -> String? {
        guard let identifier = signedApplicationIdentifier(),
              identifier.hasSuffix(".org.fatfish.m1.probe")
                || identifier.hasSuffix(".org.fatfish.m1.isolation") else { return nil }
        return identifier
    }

    static func fatfishGroup() -> String? {
        guard let identifier = signedApplicationIdentifier(),
              identifier.hasSuffix(".org.fatfish.m1.isolation") else { return nil }
        return String(identifier.dropLast("org.fatfish.m1.isolation".count)) + "org.fatfish.m1.probe"
    }

    static func policyFields() -> [String: Any] {
        ["backend": "data_protection", "file_based_login_keychain": false,
         "use_data_protection_keychain": true, "accessibility": "WhenUnlockedThisDeviceOnly",
         "synchronizable": false, "service": ownService(), "account": account,
         "isolation_app": isIsolation(), "signing_access_group_valid": accessGroup() != nil]
    }

    static func create() -> OSStatus {
        guard var attributes = query() else { return errSecMissingEntitlement }
        var key = Data(count: 32)
        defer { key.resetBytes(in: 0..<key.count) }
        let random = key.withUnsafeMutableBytes {
            SecRandomCopyBytes(kSecRandomDefault, $0.count, $0.baseAddress!)
        }
        guard random == errSecSuccess else { return random }
        attributes[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        attributes[kSecValueData as String] = key
        return SecItemAdd(attributes as CFDictionary, nil)
    }

    static func read() -> (OSStatus, Data?) {
        guard var attributes = query() else { return (errSecMissingEntitlement, nil) }
        attributes[kSecReturnData as String] = true
        attributes[kSecReturnAttributes as String] = true
        attributes[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(attributes as CFDictionary, &item)
        guard status == errSecSuccess else { return (status, nil) }
        guard let fields = item as? [String: Any],
              var key = fields[kSecValueData as String] as? Data else { return (errSecDecode, nil) }
        guard let group = accessGroup(),
              fields[kSecAttrAccessGroup as String] as? String == group,
              fields[kSecAttrAccessible as String] as? String == kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String,
              fields[kSecAttrSynchronizable as String] as? Bool == false,
              key.count == 32 else {
            key.resetBytes(in: 0..<key.count)
            return (errSecDecode, nil)
        }
        return (status, key)
    }

    static func deleteFixture() -> OSStatus {
        guard let attributes = query() else { return errSecMissingEntitlement }
        return SecItemDelete(attributes as CFDictionary)
    }

    @discardableResult
    static func sample() -> OSStatus {
        var (status, key) = read()
        defer { if key != nil { key!.resetBytes(in: 0..<key!.count) } }
        Output.emit(["spike": "SP-03", "kind": "keychain_read", "os_status": status,
                     "status": status == errSecSuccess && key?.count == 32 ? "READ_SUCCEEDED_LOCK_UNVERIFIED" : "BLOCKED",
                     "key_length_valid": key?.count == 32, "epoch": ff_epoch(),
                     "stored_policy_valid": status == errSecSuccess,
                     "signing_access_group_valid": accessGroup() != nil,
                     "backend": "data_protection", "file_based_login_keychain": false,
                     "use_data_protection_keychain": true, "accessibility": "WhenUnlockedThisDeviceOnly",
                     "synchronizable": false, "service": ownService(),
                     "physical_lock_state": "operator_must_correlate"])
        return status == errSecSuccess && key?.count != 32 ? errSecDecode : status
    }

    static func storage(library: String, directory: String, create: Bool, journal: Bool = false) -> Int32 {
        var (status, key) = read()
        defer { if key != nil { key!.resetBytes(in: 0..<key!.count) } }
        guard status == errSecSuccess, key?.count == 32 else {
            Output.emit(["spike": "SP-03", "status": "BLOCKED", "keychain_status": status,
                         "reason": "key_unavailable_no_database_opened", "disk_database_opened": false,
                         "reset_attempted": false])
            return 2
        }
        return library.withCString { library in
            directory.withCString { directory in
                key!.withUnsafeBytes { buffer in
                    let key = buffer.bindMemory(to: UInt8.self).baseAddress!
                    return journal ? ff_journal_probe(library, directory, key, create)
                        : ff_storage_probe(library, directory, key, create)
                }
            }
        }
    }

    static func fatfishQuery(namedGroup: Bool) -> [String: Any]? {
        guard isIsolation() else { return nil }
        var attributes: [String: Any] = [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: fatfishService, kSecAttrAccount as String: account,
         kSecUseDataProtectionKeychain as String: true, kSecAttrSynchronizable as String: false]
        if namedGroup {
            guard let group = fatfishGroup() else { return nil }
            attributes[kSecAttrAccessGroup as String] = group
        }
        let context = LAContext()
        context.interactionNotAllowed = true
        attributes[kSecUseAuthenticationContext as String] = context
        return attributes
    }

    static func crossCopy(namedGroup: Bool) -> OSStatus {
        guard var attributes = fatfishQuery(namedGroup: namedGroup) else { return errSecMissingEntitlement }
        attributes[kSecReturnData as String] = true
        attributes[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(attributes as CFDictionary, &item)
        if var data = item as? Data { data.resetBytes(in: 0..<data.count) }
        return status
    }

    static func cross() -> Int32 {
        guard isIsolation() else {
            Output.emit(["spike": "SP-03", "kind": "keychain_cross", "status": "BLOCKED",
                         "reason": "cross_item_requires_isolation_app", "reset_attempted": false])
            return 2
        }
        let readDefault = crossCopy(namedGroup: false)
        let readNamed = crossCopy(namedGroup: true)
        Output.emit(["spike": "SP-03", "kind": "keychain_cross", "operation": "read_default_group",
                     "os_status": readDefault, "named_foreign_group": false])
        Output.emit(["spike": "SP-03", "kind": "keychain_cross", "operation": "read_named_foreign_group",
                     "os_status": readNamed, "named_foreign_group": true])
        if readDefault == errSecSuccess || readNamed == errSecSuccess {
            Output.emit(["spike": "SP-03", "kind": "keychain_cross_summary",
                         "status": "ISOLATION_BROKEN_READ_SUCCEEDED", "reset_attempted": false,
                         "physical_lock": "NOT_RUN"])
            return 2
        }
        guard let updateQuery = fatfishQuery(namedGroup: true) else { return 2 }
        var junk = Data(count: 32)
        defer { junk.resetBytes(in: 0..<junk.count) }
        _ = junk.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, $0.count, $0.baseAddress!) }
        let updated = SecItemUpdate(updateQuery as CFDictionary, [kSecValueData as String: junk] as CFDictionary)
        let deleted = SecItemDelete(updateQuery as CFDictionary)
        Output.emit(["spike": "SP-03", "kind": "keychain_cross", "operation": "update_named_foreign_group",
                     "os_status": updated])
        Output.emit(["spike": "SP-03", "kind": "keychain_cross", "operation": "delete_named_foreign_group",
                     "os_status": deleted])
        let broken = updated == errSecSuccess || deleted == errSecSuccess
        Output.emit(["spike": "SP-03", "kind": "keychain_cross_summary",
                     "status": broken ? "ISOLATION_BROKEN" : "CROSS_ITEM_DENIED",
                     "cross_read_default_group_os_status": readDefault,
                     "cross_read_named_group_os_status": readNamed,
                     "cross_update_os_status": updated, "cross_delete_os_status": deleted,
                     "missing_entitlement_only": false, "physical_lock": "NOT_RUN",
                     "release_approved": false])
        return broken ? 2 : 0
    }

    static func crossRead() -> Int32 {
        guard isIsolation() else {
            Output.blocked("cross_item_requires_isolation_app")
            return 2
        }
        let readDefault = crossCopy(namedGroup: false)
        let readNamed = crossCopy(namedGroup: true)
        let denied = readDefault == errSecItemNotFound && readNamed == errSecMissingEntitlement
        Output.emit(["spike": "SP-03", "kind": "keychain_cross_read",
                     "status": denied ? "CROSS_READ_DENIED" : "UNEXPECTED_CROSS_READ_RESULT",
                     "cross_read_default_group_os_status": readDefault,
                     "cross_read_named_group_os_status": readNamed,
                     "mutation_attempted": false, "physical_lock": "NOT_RUN"])
        return denied ? 0 : 2
    }

    static func holdOpen(library: String, directory: String) -> Int32 {
        var (status, key) = read()
        defer { if key != nil { key!.resetBytes(in: 0..<key!.count) } }
        guard status == errSecSuccess, key?.count == 32 else {
            Output.emit(["spike": "SP-03", "status": "BLOCKED", "keychain_status": status,
                         "reason": "key_unavailable_no_database_opened", "disk_database_opened": false,
                         "reset_attempted": false, "physical_lock": "NOT_RUN"])
            return 2
        }
        return library.withCString { library in
            directory.withCString { directory in
                key!.withUnsafeBytes { buffer in
                    ff_journal_hold_open(library, directory, buffer.bindMemory(to: UInt8.self).baseAddress!)
                }
            }
        }
    }
}

@MainActor
final class WindowFixtures {
    static var windows: [NSWindow] = []
    static var finished = false

    static func make(_ color: NSColor, frame: NSRect, floating: Bool = false) -> NSWindow {
        let window = NSWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.backgroundColor = color
        window.colorSpace = .sRGB
        window.isOpaque = true
        window.hasShadow = false
        window.isReleasedWhenClosed = false
        if floating { window.level = .floating }
        window.orderFrontRegardless()
        windows.append(window)
        return window
    }

    static func finish(_ fields: [String: Any], code: Int32) {
        guard !finished else { return }
        finished = true
        Output.emit(fields)
        for window in windows { window.orderOut(nil) }
        NSApp.stop(nil)
        exit(code)
    }

    static func run(_ fixture: String) {
        let requestedEpoch = ff_epoch()
        guard CGPreflightScreenCaptureAccess() else {
            finish(["spike": "SP-02", "status": "BLOCKED", "reason": "screen_permission_missing_no_request"], code: 2)
            return
        }
        let screens = NSScreen.screens
        guard let screen = fixture == "multiple-monitors" ? screens.dropFirst().first : screens.first else {
            finish(["spike": "SP-02", "status": "BLOCKED", "reason": "required_display_missing"], code: 2)
            return
        }
        let frame = NSRect(x: screen.visibleFrame.minX + 40, y: screen.visibleFrame.minY + 40, width: 640, height: 400)
        let a = make(NSColor(srgbRed: 0, green: 1, blue: 0, alpha: 1), frame: frame)
        let source: UInt32 = 1
        if ["occlusion", "overlays", "menus"].contains(fixture) {
            _ = make(.magenta, frame: frame.insetBy(dx: 100, dy: 80), floating: fixture == "overlays")
        }
        if fixture == "aba" {
            let b = make(NSColor(srgbRed: 0, green: 0, blue: 1, alpha: 1), frame: frame.offsetBy(dx: 80, dy: 80))
            b.orderOut(nil)
        }
        // Hard deadline, including menu tracking; no unbounded native callback.
        DispatchQueue.main.asyncAfter(deadline: .now() + 15) {
            finish(["spike": "SP-02", "status": "BLOCKED", "reason": "native_timeout"], code: 2)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) {
            Task { @MainActor in await capture(a, source: source, fixture: fixture, epoch: requestedEpoch) }
        }
        if fixture == "menus" {
            let menu = NSMenu(title: "SYNTHETIC_MENU")
            menu.addItem(withTitle: "FORBIDDEN_SYNTHETIC_MENU", action: nil, keyEquivalent: "")
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) {
                menu.popUp(positioning: nil, at: NSPoint(x: 160, y: 140), in: a.contentView)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 3) { menu.cancelTracking() }
        }
    }

    static func capture(_ ownWindow: NSWindow, source: UInt32, fixture: String, epoch: UInt64) async {
        let startingFrame = ownWindow.frame
        do {
            guard #available(macOS 14.0, *) else { throw FixtureError.unavailable }
            guard epoch == ff_epoch(), SessionSignals.guiAvailable(), CGPreflightScreenCaptureAccess()
            else { throw FixtureError.identity }
            guard ownWindow.isVisible, !ownWindow.isMiniaturized else { throw FixtureError.identity }
            // SC enumerates metadata transiently. No names/titles/foreign IDs are
            // logged. Only our retained NSWindow AND this process may be selected.
            let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
            guard let selected = content.windows.first(where: {
                $0.windowID == CGWindowID(ownWindow.windowNumber)
                    && $0.owningApplication?.processID == ProcessInfo.processInfo.processIdentifier
            }) else { throw FixtureError.identity }
            let filter = SCContentFilter(desktopIndependentWindow: selected)
            let scale = CGFloat(filter.pointPixelScale)
            let width = filter.contentRect.width * scale
            let height = filter.contentRect.height * scale
            let overlaps = NSScreen.screens.filter { $0.frame.intersects(ownWindow.frame) }
            guard overlaps.count == 1, scale.isFinite, scale > 0,
                  width.isFinite, height.isFinite, width > 0, height > 0,
                  width.rounded() == width, height.rounded() == height,
                  width * height <= 8_000_000,
                  filter.contentRect.size == ownWindow.frame.size else { throw FixtureError.geometry }
            let configuration = SCStreamConfiguration()
            configuration.width = Int(width)
            configuration.height = Int(height)
            configuration.showsCursor = false
            configuration.capturesAudio = false
            configuration.ignoreShadowsSingleWindow = true
            configuration.colorSpaceName = CGColorSpace.sRGB
            if #available(macOS 14.2, *) { configuration.includeChildWindows = false }
            guard epoch == ff_epoch(), ownWindow.frame == startingFrame,
                  SessionSignals.guiAvailable(), CGPreflightScreenCaptureAccess()
            else { throw FixtureError.identity }
            // Request one window surface. There is no display/rectangle fallback.
            let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration)
            if fixture == "aba" {
                windows[1].orderFrontRegardless(); ff_session_event(8)
                windows[1].orderOut(nil); ff_session_event(8)
            }
            guard epoch == ff_epoch() else {
                finish(["spike": "SP-02", "fixture": fixture, "status": "STALE_CALLBACK_REJECTED",
                        "evidence_kind": "synthetic_source_generation_injection", "pixels_persisted": false], code: 0)
                return
            }
            guard ownWindow.isVisible, ownWindow.frame == startingFrame,
                  ownWindow.screen?.backingScaleFactor == scale,
                  image.width == Int(width), image.height == Int(height),
                  selected.windowID == CGWindowID(ownWindow.windowNumber) else { throw FixtureError.geometry }
            var rgba = [UInt8](repeating: 0, count: image.width * image.height * 4)
            let valid = rgba.withUnsafeMutableBytes { buffer -> Bool in
                guard let colorSpace = CGColorSpace(name: CGColorSpace.sRGB),
                      let context = CGContext(data: buffer.baseAddress, width: image.width, height: image.height,
                                              bitsPerComponent: 8, bytesPerRow: image.width * 4, space: colorSpace,
                                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)
                else { return false }
                context.interpolationQuality = .none
                context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
                return ff_check_pixels(buffer.bindMemory(to: UInt8.self).baseAddress!, buffer.count,
                                       image.width, image.height, source, epoch)
            }
            _ = rgba.withUnsafeMutableBytes { $0.initializeMemory(as: UInt8.self, repeating: 0) }
            finish(["spike": "SP-02", "fixture": fixture, "status": valid ? "FIXTURE_PIXELS_PASS" : "BLOCKED",
                    "surface": "window_surface", "scale": scale, "width": image.width, "height": image.height,
                    "foreign_pixel_or_geometry_detected": !valid, "pixels_persisted": false,
                    "evidence_kind": "one_native_synthetic_window"], code: valid ? 0 : 2)
        } catch {
            // Never log NSError descriptions: framework errors may include names.
            finish(["spike": "SP-02", "fixture": fixture, "status": "BLOCKED",
                    "reason": "native_capture_or_geometry_unverified", "error_code": (error as NSError).code], code: 2)
        }
    }
    enum FixtureError: Error { case unavailable, identity, geometry }
}

@main
@MainActor
final class Probe {
    static func main() {
        let args = Array(CommandLine.arguments.dropFirst())
        guard let command = args.first else {
            Output.blocked("explicit_probe_command_required"); exit(2)
        }
        // BRA-170: SQLCipher is linked into the Rust core. A library path would be
        // ignored, so refuse it (exit 64) instead; these verbs take "" in its slot.
        let libraryIndex: [String: Int] = [
            "sqlcipher-inspect": 1, "journal-create": 1, "journal-reopen": 1, "journal-hold": 1,
            "storage-create": 1, "storage-reopen": 1,
            "owner-controls": 2, "owner-ax-new-window": 2, "owner-ax-rehearsal": 2,
        ]
        if let index = libraryIndex[command], args.count > index, !args[index].isEmpty {
            Output.emit(["spike": "SP-03", "status": "BLOCKED", "reason": "library_argument_unsupported",
                         "disk_database_opened": false, "reset_attempted": false]); exit(64)
        }
        if command == "preflight", args.count == 1 { SessionSignals.preflight(); return }
        if command == "keychain-create", args.count == 1 {
            let status = KeychainProbe.create()
            Output.emit(["spike": "SP-03", "kind": "keychain_create", "os_status": status,
                         "signing_access_group_valid": KeychainProbe.accessGroup() != nil,
                         "status": status == errSecSuccess ? "ITEM_CREATED_LOCK_UNVERIFIED" : "BLOCKED"])
            exit(status == errSecSuccess ? 0 : 2)
        }
        if command == "keychain-read", args.count == 1 {
            exit(KeychainProbe.sample() == errSecSuccess ? 0 : 2)
        }
        if command == "keychain-delete-fixture", args.count == 1 {
            let status = KeychainProbe.deleteFixture()
            Output.emit(["spike": "SP-03", "kind": "keychain_delete_fixture", "os_status": status,
                         "signing_access_group_valid": KeychainProbe.accessGroup() != nil,
                         "status": status == errSecSuccess ? "ITEM_DELETED" : "BLOCKED"])
            exit(status == errSecSuccess ? 0 : 2)
        }
        if command == "sqlcipher-inspect", args.count == 2 {
            exit(args[1].withCString { ff_sqlcipher_inspect($0) })
        }
        if ["journal-create", "journal-reopen"].contains(command), args.count == 3 {
            exit(KeychainProbe.storage(library: args[1], directory: args[2],
                                       create: command == "journal-create", journal: true))
        }
        if ["storage-create", "storage-reopen"].contains(command), args.count == 3 {
            exit(KeychainProbe.storage(library: args[1], directory: args[2], create: command == "storage-create"))
        }
        if command == "keychain-policy", args.count == 1 {
            var fields = KeychainProbe.policyFields()
            fields["spike"] = "SP-03"
            fields["kind"] = "keychain_policy"
            fields["physical_lock_state"] = "operator_must_correlate"
            Output.emit(fields)
            exit(KeychainProbe.accessGroup() != nil ? 0 : 2)
        }
        if command == "keychain-cross", args.count == 1 {
            exit(KeychainProbe.cross())
        }
        if command == "keychain-cross-read", args.count == 1 {
            exit(KeychainProbe.crossRead())
        }
        if command == "journal-hold", args.count == 4,
           let seconds = Double(args[3]), seconds.isFinite, (1...600).contains(seconds) {
            guard KeychainProbe.holdOpen(library: args[1], directory: args[2]) == 0 else { exit(2) }
            if SessionSignals.guiAvailable() {
                _ = NSApplication.shared
                NSApp.setActivationPolicy(.accessory)
                SessionSignals.install()
            }
            KeychainProbe.sample()
            _ = ff_journal_hold_sample()
            Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in
                KeychainProbe.sample()
                _ = ff_journal_hold_sample()
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + seconds) {
                _ = ff_journal_hold_sample()
                _ = ff_journal_hold_close()
                Output.emit(["kind": "journal_hold_complete", "duration_seconds": seconds,
                             "physical_lock": "NOT_RUN", "release_approved": false])
                exit(0)
            }
            if SessionSignals.guiAvailable() { NSApp.run() } else { RunLoop.main.run() }
            return
        }
        if command == "owner-controls", args.count == 4, ["create", "reopen"].contains(args[1]) {
            OwnerPanel.run(library: args[2], directory: args[3], create: args[1] == "create"); return
        }
        if command == "owner-ax-discover", args.count == 2, let pid = Int32(args[1]), pid > 0 {
            guard SessionSignals.ownerSessionNotDenied() else {
                Output.blocked("owner_session_unverified_no_binding_read"); exit(2)
            }
            exit(ff_owner_ax_discover(pid))
        }
        if command == "owner-ax-check", args.count == 4,
           let pid = Int32(args[1]), pid > 0, let start = UInt64(args[2]), start > 0 {
            guard SessionSignals.ownerSessionNotDenied() else {
                Output.blocked("owner_session_unverified_no_binding_read"); exit(2)
            }
            exit(args[3].withCString { ff_owner_ax_check(pid, start, $0) })
        }
        if command == "owner-ax-new-window", args.count == 7,
           ["create", "reopen"].contains(args[1]),
           let pid = Int32(args[4]), pid > 0, let start = UInt64(args[5]), start > 0,
           let seconds = UInt64(args[6]), (1...600).contains(seconds) {
            OwnerPanel.run(library: args[2], directory: args[3], create: args[1] == "create",
                rehearsal: .init(pid: pid, start: start, token: nil, seconds: seconds))
            return
        }
        if command == "owner-ax-rehearsal", args.count == 8,
           ["create", "reopen"].contains(args[1]),
           let pid = Int32(args[4]), pid > 0, let start = UInt64(args[5]), start > 0,
           let seconds = UInt64(args[7]), (1...600).contains(seconds) {
            OwnerPanel.run(library: args[2], directory: args[3], create: args[1] == "create",
                rehearsal: .init(pid: pid, start: start, token: args[6], seconds: seconds))
            return
        }
        guard SessionSignals.guiAvailable() else {
            Output.blocked("console_session_unavailable_no_appkit_or_capture"); exit(2)
        }
        _ = NSApplication.shared
        NSApp.setActivationPolicy(.accessory)
        SessionSignals.install()
        if ["watch-session", "watch-keychain"].contains(command), args.count == 2,
           let seconds = Double(args[1]), seconds.isFinite, (1...600).contains(seconds) {
            SessionSignals.preflight()
            if command == "watch-keychain" {
                KeychainProbe.sample()
                Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in KeychainProbe.sample() }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + seconds) {
                Output.emit(["kind": "watch_complete", "duration_seconds": seconds])
                exit(0)
            }
            NSApp.run()
        } else if command == "windows", args.count == 2,
                  ["baseline", "occlusion", "overlays", "menus", "multiple-monitors", "scaling", "aba"].contains(args[1]) {
            WindowFixtures.run(args[1])
            NSApp.run()
        } else {
            Output.blocked("unknown_or_unbounded_probe_command"); exit(2)
        }
    }
}
