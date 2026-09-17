import AppKit

// Thin operational owner panel. Not the M1.6 spine. Requested state stays
// visible until the Rust session confirms it. Stop is independent of Close.
@MainActor
final class OwnerPanel: NSObject, NSWindowDelegate {
    struct AxRehearsal {
        let pid: Int32
        let start: UInt64
        let token: String?
        let seconds: UInt64
    }
    static var shared: OwnerPanel?
    private var window: NSWindow?
    private var permitted: NSTextField!
    private var happening: NSTextField!
    private var retained: NSTextField!
    private var failure: NSTextField!
    private var hits: NSTextView!
    private var marker: NSTextField!
    private var search: NSTextField!
    private var statusItem: NSStatusItem?
    private var sessionBlocked = false
    private var rehearsal = false
    private var samplingTimer: Timer?

    static func run(library: String, directory: String, create: Bool, rehearsal: AxRehearsal? = nil) {
        guard SessionSignals.guiAvailable() else {
            Output.blocked("console_session_unavailable_no_appkit_or_capture")
            exit(2)
        }
        _ = NSApplication.shared
        NSApp.setActivationPolicy(.accessory)
        SessionSignals.install()
        let openingEpoch = ff_epoch()
        if let rehearsal {
            if let token = rehearsal.token {
                guard token.withCString({ ff_owner_ax_check(rehearsal.pid, rehearsal.start, $0) }) == 0 else { exit(2) }
            } else {
                guard selectNewWindow(rehearsal, epoch: openingEpoch) else { exit(2) }
            }
        }
        guard open(library: library, directory: directory, create: create, rehearsal: rehearsal) == 0 else { exit(2) }
        guard ff_epoch() == openingEpoch, SessionSignals.ownerSessionNotDenied() else {
            SessionSignals.signal(9)
            Output.blocked("owner_session_changed_journal_closed")
            exit(2)
        }
        let panel = OwnerPanel()
        panel.rehearsal = rehearsal != nil
        OwnerPanel.shared = panel
        panel.show()
        if panel.rehearsal {
            let timer = Timer(timeInterval: 0.5, repeats: true) { [weak panel] _ in
                MainActor.assumeIsolated { panel?.sample() }
            }
            panel.samplingTimer = timer
            RunLoop.main.add(timer, forMode: .common)
        }
        NSApp.run()
    }

    private static func selectNewWindow(_ rehearsal: AxRehearsal, epoch: UInt64) -> Bool {
        var ready = false
        defer { if !ready { ff_owner_ax_select_cancel() } }
        guard SessionSignals.ownerSessionNotDenied(), AXIsProcessTrusted(), ff_epoch() == epoch,
              ff_owner_ax_select_begin(rehearsal.pid, rehearsal.start, rehearsal.seconds, epoch) == 0 else { return false }
        while true {
            guard SessionSignals.ownerSessionNotDenied(), AXIsProcessTrusted(), ff_epoch() == epoch else {
                Output.blocked("selection_session_or_permission_changed")
                return false
            }
            let status = ff_owner_ax_select_poll(epoch)
            if status == 0 {
                ready = SessionSignals.ownerSessionNotDenied() && AXIsProcessTrusted() && ff_epoch() == epoch
                return ready
            }
            guard status == 1 else { return false }
            // Rust holds no borrow while the run loop delivers session notifications.
            _ = RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.1))
        }
    }

    private static func open(library: String, directory: String, create: Bool, rehearsal: AxRehearsal?) -> Int32 {
        let selected = rehearsal != nil && rehearsal?.token == nil
        defer { if selected { ff_owner_ax_select_cancel() } }
        let epoch = ff_epoch()
        guard SessionSignals.ownerSessionNotDenied() else {
            Output.blocked("owner_session_unverified_no_database_opened")
            return 2
        }
        if selected {
            guard AXIsProcessTrusted(), ff_owner_ax_select_poll(epoch) == 0,
                  ff_epoch() == epoch, SessionSignals.ownerSessionNotDenied() else { return 2 }
        }
        var (status, key) = KeychainProbe.read()
        defer { if key != nil { key!.resetBytes(in: 0..<key!.count) } }
        guard status == errSecSuccess, key?.count == 32 else {
            Output.emit(["kind": "owner_controls", "status": "BLOCKED",
                         "reason": "key_unavailable_no_database_opened"])
            return 2
        }
        guard ff_epoch() == epoch, SessionSignals.ownerSessionNotDenied() else {
            Output.blocked("owner_session_changed_no_database_opened")
            return 2
        }
        return library.withCString { library in
            directory.withCString { directory in
                key!.withUnsafeBytes { buffer in
                    if let rehearsal {
                        guard let token = rehearsal.token else {
                            return ff_owner_ax_new_open(library, directory,
                                buffer.bindMemory(to: UInt8.self).baseAddress!, create, epoch)
                        }
                        return token.withCString { token in
                            ff_owner_ax_open(library, directory,
                                buffer.bindMemory(to: UInt8.self).baseAddress!, create,
                                rehearsal.pid, rehearsal.start, token, rehearsal.seconds)
                        }
                    }
                    return ff_owner_open(library, directory,
                                  buffer.bindMemory(to: UInt8.self).baseAddress!, create)
                }
            }
        }
    }

    func show() {
        let window = NSWindow(
            contentRect: NSRect(x: 120, y: 120, width: 420, height: 640),
            styleMask: [.titled, .closable, .miniaturizable],
            backing: .buffered, defer: false)
        window.title = rehearsal ? "fatfish · TextEdit trial" : "fatfish"
        window.backgroundColor = NSColor(srgbRed: 16/255, green: 17/255, blue: 19/255, alpha: 1)
        window.isReleasedWhenClosed = false
        window.delegate = self
        let content = NSView(frame: window.contentView!.bounds)
        content.autoresizingMask = [.width, .height]
        permitted = label(y: 580)
        happening = label(y: 550)
        retained = label(y: 520)
        failure = label(y: 490)
        failure.textColor = NSColor(srgbRed: 232/255, green: 191/255, blue: 122/255, alpha: 1)
        content.addSubview(permitted)
        content.addSubview(happening)
        content.addSubview(retained)
        content.addSubview(failure)
        var x: CGFloat = 20
        for (title, action) in [("Enroll", #selector(enroll)), ("Start", #selector(start)),
                                ("Pause", #selector(pause)), ("Revoke", #selector(revoke)),
                                ("Forget", #selector(forget))] {
            let button = NSButton(title: title, target: self, action: action)
            button.bezelStyle = .flexiblePush
            button.frame = NSRect(x: x, y: 440, width: 72, height: 32)
            x += 76
            content.addSubview(button)
        }
        marker = NSTextField(string: "")
        marker.placeholderString = "Synthetic marker (1–512 UTF-8 bytes)"
        marker.setAccessibilityLabel("Synthetic marker")
        marker.frame = NSRect(x: 20, y: 400, width: 268, height: 24)
        content.addSubview(marker)
        marker.isHidden = rehearsal
        let record = NSButton(title: "Add marker", target: self, action: #selector(record))
        record.bezelStyle = .flexiblePush
        record.frame = NSRect(x: 296, y: 396, width: 104, height: 32)
        content.addSubview(record)
        record.isHidden = rehearsal
        search = NSTextField(string: "")
        search.placeholderString = "Search journal; empty shows recent"
        search.setAccessibilityLabel("Search journal")
        search.frame = NSRect(x: 20, y: 360, width: 268, height: 24)
        content.addSubview(search)
        let inspect = NSButton(title: "Inspect", target: self, action: #selector(inspect))
        inspect.bezelStyle = .flexiblePush
        inspect.frame = NSRect(x: 296, y: 356, width: 104, height: 32)
        content.addSubview(inspect)
        let poll = NSButton(title: "Wait for ack", target: self, action: #selector(poll))
        poll.bezelStyle = .flexiblePush
        poll.frame = NSRect(x: 20, y: 316, width: 110, height: 32)
        content.addSubview(poll)
        hits = NSTextView(frame: NSRect(x: 20, y: 20, width: 380, height: 280))
        hits.isEditable = false
        hits.drawsBackground = false
        hits.textColor = NSColor(srgbRed: 245/255, green: 246/255, blue: 247/255, alpha: 1)
        hits.font = NSFont.monospacedSystemFont(ofSize: 13, weight: .regular)
        hits.setAccessibilityLabel(rehearsal ? "Retained text" : "Retained synthetic markers")
        content.addSubview(hits)
        window.contentView = content
        window.orderFrontRegardless()
        self.window = window
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.title = "Stop"
        item.button?.target = self
        item.button?.action = #selector(stop)
        statusItem = item
        if checkSession() { refresh() }
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        samplingTimer?.invalidate()
        _ = "close".withCString { ff_owner_cmd($0, nil) }
        refresh()
        Output.emit(["kind": "owner_controls", "event": "window_closed_stop",
                     "stop_completed": snapshot()?["stop_completed"] as? Bool ?? false])
        NSApp.terminate(nil)
        return true
    }

    func sessionChanged() {
        guard !sessionBlocked else { return }
        sessionBlocked = true
        samplingTimer?.invalidate()
        for field in [marker, search].compactMap({ $0 }) {
            field.currentEditor()?.undoManager?.removeAllActions()
            field.currentEditor()?.string = ""
            field.stringValue = ""
            field.isEnabled = false
        }
        hits?.string = ""
        window?.undoManager?.removeAllActions()
        for button in window?.contentView?.subviews.compactMap({ $0 as? NSButton }) ?? [] {
            button.isEnabled = false
        }
        refresh()
        let state = snapshot()
        Output.emit(["kind": "owner_controls", "event": "session_blocked",
                     "barrier_confirmed": state?["stop_completed"] as? Bool ?? false,
                     "journal_open": state?["journal_open"] as? Bool ?? true,
                     "native_views_cleared": true, "resume_requires_reopen": true])
    }

    func checkSession() -> Bool {
        guard !sessionBlocked else { return false }
        guard !rehearsal || AXIsProcessTrusted() else {
            SessionSignals.signal(12)
            return false
        }
        let checkingEpoch = ff_epoch()
        guard SessionSignals.ownerSessionNotDenied() else {
            SessionSignals.signal(9)
            return false
        }
        var (status, key) = KeychainProbe.read()
        defer { if key != nil { key!.resetBytes(in: 0..<key!.count) } }
        guard !sessionBlocked else { return false }
        guard status == errSecSuccess, key?.count == 32 else {
            SessionSignals.signal(10)
            return false
        }
        guard ff_epoch() == checkingEpoch, SessionSignals.ownerSessionNotDenied(),
              !rehearsal || AXIsProcessTrusted() else {
            SessionSignals.signal(9)
            return false
        }
        return true
    }

    // Called while Rust holds OWNER: no signals, owner calls, or event pumping.
    private static func rehearsalAuthority() -> Bool {
        guard SessionSignals.ownerSessionNotDenied(), AXIsProcessTrusted() else { return false }
        var (status, key) = KeychainProbe.read()
        defer { if key != nil { key!.resetBytes(in: 0..<key!.count) } }
        return status == errSecSuccess && key?.count == 32
            && SessionSignals.ownerSessionNotDenied() && AXIsProcessTrusted()
    }

    private func sample() {
        guard rehearsal, checkSession() else { return }
        let epoch = ff_epoch()
        let status = ff_owner_ax_tick(epoch, {
            MainActor.assumeIsolated { OwnerPanel.rehearsalAuthority() }
        })
        if status != 0 {
            SessionSignals.signal(12)
            return
        }
        refresh(protectedEpoch: epoch)
    }

    @objc func enroll() { send("enroll") }
    @objc func start() { send("start") }
    @objc func pause() { send("pause") }
    @objc func poll() { send("poll") }
    @objc func stop() { send("stop") }
    @objc func revoke() { send("revoke") }
    @objc func forget() { send("forget") }
    @objc func record() { send("record", arg: marker.stringValue) }
    @objc func inspect() { send("inspect", arg: search.stringValue) }

    private func send(_ command: String, arg: String = "") {
        let safety = ["pause", "stop", "poll"].contains(command)
        guard safety || checkSession() else { return }
        let epoch = ff_epoch()
        guard !arg.utf8.contains(0) else {
            failure.stringValue = "Text cannot contain a NUL character"
            return
        }
        _ = command.withCString { command in
            arg.withCString { ff_owner_cmd(command, $0) }
        }
        if snapshot()?["session_blocked"] as? Bool == true { sessionChanged() }
        refresh(protectedEpoch: safety ? nil : epoch)
    }

    private func refresh(protectedEpoch: UInt64? = nil) {
        guard let fields = snapshot() else { return }
        var body = ""
        if let epoch = protectedEpoch {
            if let hits = fields["hits"] as? [[String: Any]] {
                for hit in hits {
                    body += "\(hit["source"] as? String ?? "") · \(hit["wall_start"] as? String ?? "") – \(hit["wall_end"] as? String ?? "")\n"
                    body += "\(hit["text"] as? String ?? "")\n\n"
                    if hit["truncated"] as? Bool == true { body += "… (preview)\n\n" }
                }
            }
            guard checkSession() else { return }
            guard ff_epoch() == epoch else {
                SessionSignals.signal(9)
                return
            }
        }
        permitted.stringValue = "Permitted    \(fields["permitted"] as? String ?? "")"
        happening.stringValue = "Happening    \(fields["happening"] as? String ?? "")"
        retained.stringValue = "Retained     \(fields["retained"] as? String ?? "")"
        if sessionBlocked {
            failure.stringValue = fields["stop_completed"] as? Bool == true
                ? "Blocked. Close and reopen this journal."
                : "Blocked; stop unconfirmed. Close and reopen."
        } else {
            failure.stringValue = fields["failure"] as? String ?? ""
        }
        hits.string = body
        let happening = fields["happening"] as? String ?? ""
        statusItem?.button?.title = sessionBlocked ? "Blocked" : happening == "Stopped" ? "Stopped" : "Stop"
        statusItem?.button?.isEnabled = !sessionBlocked
    }

    private func snapshot() -> [String: Any]? {
        var buf = [UInt8](repeating: 0, count: rehearsal ? 65_536 : 16_384)
        defer { _ = buf.withUnsafeMutableBytes { $0.initializeMemory(as: UInt8.self, repeating: 0) } }
        let n = buf.withUnsafeMutableBytes { ff_owner_view($0.bindMemory(to: UInt8.self).baseAddress!, $0.count) }
        guard n > 0 else { return nil }
        return try? JSONSerialization.jsonObject(with: Data(buf.prefix(Int(n)))) as? [String: Any]
    }

    private func label(y: CGFloat) -> NSTextField {
        let field = NSTextField(labelWithString: "")
        field.frame = NSRect(x: 20, y: y, width: 380, height: 22)
        field.textColor = NSColor(srgbRed: 245/255, green: 246/255, blue: 247/255, alpha: 1)
        field.font = NSFont.systemFont(ofSize: 15)
        return field
    }
}
