import AppKit

// Thin operational owner panel. Not the M1.6 spine. Requested state stays
// visible until the Rust session confirms it. Stop is independent of Close.
@MainActor
final class OwnerPanel: NSObject, NSWindowDelegate {
    static var shared: OwnerPanel?
    private var window: NSWindow?
    private var permitted: NSTextField!
    private var happening: NSTextField!
    private var retained: NSTextField!
    private var failure: NSTextField!
    private var hits: NSTextView!
    private var statusItem: NSStatusItem?

    static func run(library: String, directory: String) {
        guard SessionSignals.guiAvailable() else {
            Output.blocked("console_session_unavailable_no_appkit_or_capture")
            exit(2)
        }
        var (status, key) = KeychainProbe.read()
        defer { if key != nil { key!.resetBytes(in: 0..<key!.count) } }
        guard status == errSecSuccess, key?.count == 32 else {
            Output.emit(["kind": "owner_controls", "status": "BLOCKED",
                         "reason": "key_unavailable_no_database_opened"])
            exit(2)
        }
        let opened = library.withCString { library in
            directory.withCString { directory in
                key!.withUnsafeBytes { buffer in
                    ff_owner_open(library, directory,
                                  buffer.bindMemory(to: UInt8.self).baseAddress!, true)
                }
            }
        }
        guard opened == 0 else { exit(2) }
        _ = NSApplication.shared
        NSApp.setActivationPolicy(.accessory)
        let panel = OwnerPanel()
        OwnerPanel.shared = panel
        panel.show()
        NSApp.run()
    }

    func show() {
        let window = NSWindow(
            contentRect: NSRect(x: 120, y: 120, width: 420, height: 560),
            styleMask: [.titled, .closable, .miniaturizable],
            backing: .buffered, defer: false)
        window.title = "fatfish"
        window.backgroundColor = NSColor(srgbRed: 16/255, green: 17/255, blue: 19/255, alpha: 1)
        window.isReleasedWhenClosed = false
        window.delegate = self
        let content = NSView(frame: window.contentView!.bounds)
        content.autoresizingMask = [.width, .height]
        permitted = label(y: 500)
        happening = label(y: 470)
        retained = label(y: 440)
        failure = label(y: 410)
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
            button.frame = NSRect(x: x, y: 360, width: 72, height: 32)
            x += 76
            content.addSubview(button)
        }
        let search = NSButton(title: "Inspect", target: self, action: #selector(inspect))
        search.bezelStyle = .flexiblePush
        search.frame = NSRect(x: 20, y: 318, width: 80, height: 32)
        content.addSubview(search)
        let poll = NSButton(title: "Wait for ack", target: self, action: #selector(poll))
        poll.bezelStyle = .flexiblePush
        poll.frame = NSRect(x: 108, y: 318, width: 110, height: 32)
        content.addSubview(poll)
        hits = NSTextView(frame: NSRect(x: 20, y: 20, width: 380, height: 280))
        hits.isEditable = false
        hits.drawsBackground = false
        hits.textColor = NSColor(srgbRed: 245/255, green: 246/255, blue: 247/255, alpha: 1)
        hits.font = NSFont.monospacedSystemFont(ofSize: 13, weight: .regular)
        content.addSubview(hits)
        window.contentView = content
        window.orderFrontRegardless()
        self.window = window
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.title = "Stop"
        item.button?.target = self
        item.button?.action = #selector(stop)
        statusItem = item
        refresh()
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        _ = "close".withCString { ff_owner_cmd($0, nil) }
        refresh()
        Output.emit(["kind": "owner_controls", "event": "window_closed_stop",
                     "stop_completed": snapshot()?["stop_completed"] as? Bool ?? false])
        return true
    }

    @objc func enroll() { send("enroll") }
    @objc func start() { send("start") }
    @objc func pause() { send("pause") }
    @objc func poll() { send("poll") }
    @objc func stop() { send("stop") }
    @objc func revoke() { send("revoke") }
    @objc func forget() { send("forget") }
    @objc func inspect() { send("inspect") }

    private func send(_ command: String) {
        _ = command.withCString { ff_owner_cmd($0, nil) }
        refresh()
    }

    private func refresh() {
        guard let fields = snapshot() else { return }
        permitted.stringValue = "Permitted    \(fields["permitted"] as? String ?? "")"
        happening.stringValue = "Happening    \(fields["happening"] as? String ?? "")"
        retained.stringValue = "Retained     \(fields["retained"] as? String ?? "")"
        failure.stringValue = fields["failure"] as? String ?? ""
        var body = ""
        if let hits = fields["hits"] as? [[String: Any]] {
            for hit in hits {
                body += "\(hit["source"] as? String ?? "") · \(hit["wall_start"] as? String ?? "") – \(hit["wall_end"] as? String ?? "")\n"
                body += "\(hit["text"] as? String ?? "")\n\n"
            }
        }
        hits.string = body
        let happening = fields["happening"] as? String ?? ""
        statusItem?.button?.title = happening == "Stopped" ? "Stopped" : "Stop"
    }

    private func snapshot() -> [String: Any]? {
        var buf = [UInt8](repeating: 0, count: 16_384)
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
