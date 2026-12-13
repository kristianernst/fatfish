import ApplicationServices
import FatfishAppKit
import Foundation

/// A control title is extra evidence, never a reason to expand a share. A single
/// window needs both the selected process and window. The picker shares whole apps.
struct OnboardControlScope: Sendable {
    let pid: pid_t
    let title: String
    let point: CGPoint
    private let windowRect: CGRect?

    init?(pid: pid_t, targetPID: pid_t?, windowNumber: Int, windowID: CGWindowID?,
          rect: CGRect, point: CGPoint, title: String) {
        guard rect.contains(point), pid > 0, !title.isEmpty else { return nil }
        if let targetPID {
            guard targetPID == pid, let windowID, windowID > 0,
                windowNumber == 0 || windowNumber == Int(windowID) else { return nil }
            windowRect = rect
        } else {
            guard windowID == nil else { return nil }
            windowRect = nil
        }
        self.pid = pid
        self.title = title
        self.point = point
    }

    func matches(window: CGRect, title: String?) -> Bool {
        guard title == self.title, window.contains(point) else { return false }
        guard let rect = windowRect else { return true }
        // AX and SC can round the same Retina edges to different whole points.
        return abs(rect.minX - window.minX) <= 2 && abs(rect.maxX - window.maxX) <= 2 &&
            abs(rect.minY - window.minY) <= 2 && abs(rect.maxY - window.maxY) <= 2
    }

    static func permits(role: String, subrole: String?) -> Bool {
        guard subrole != kAXSecureTextFieldSubrole else { return false }
        switch role {
        case "AXButton", "AXCheckBox", "AXRadioButton", "AXTab", "AXSwitch",
            "AXDisclosureTriangle", "AXMenuButton", "AXPopUpButton": return true
        default: return false
        }
    }

    static func shortTitle(_ raw: String?) -> String? {
        guard let raw, raw.utf8.count <= 256, raw.rangeOfCharacter(from: .controlCharacters) == nil else { return nil }
        let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, text.count <= 64, !text.contains("://"), !text.contains("@"),
            !text.contains("/"), !text.contains("\\"),
            text.split(whereSeparator: \.isWhitespace).allSatisfy({ $0.count < 24 }),
            OnboardCapturedText.canShow(text)
        else { return nil }
        return text
    }

    /// Hit-test the shared application only. Read a title only after verifying the
    /// element, its role, the owning focused window and an uninterrupted open gate.
    func read(allowed: () -> Bool) -> [String: String]? {
        guard allowed() else { return nil }
        let app = AXUIElementCreateApplication(pid)
        var element: AXUIElement?
        var owner: pid_t = 0
        guard AXUIElementSetMessagingTimeout(app, 0.045) == .success,
            AXUIElementCopyElementAtPosition(app, Float(point.x), Float(point.y), &element) == .success,
            let element, AXUIElementGetPid(element, &owner) == .success, owner == pid, allowed(),
            AXUIElementSetMessagingTimeout(element, 0.045) == .success,
            let role = AXHelper.attribute(element, kAXRoleAttribute) as? String,
            Self.permits(role: role, subrole: AXHelper.attribute(element, kAXSubroleAttribute) as? String),
            allowed(), let window = AXHelper.element(AXHelper.attribute(element, kAXWindowAttribute)),
            let focused = AXHelper.element(AXHelper.attribute(app, kAXFocusedWindowAttribute)), CFEqual(window, focused),
            AXUIElementSetMessagingTimeout(window, 0.045) == .success, allowed(),
            let rect = OnboardInteractionMonitor.axWindowFrame(window),
            matches(window: rect, title: AXHelper.attribute(window, kAXTitleAttribute) as? String),
            allowed(), let bounds = OnboardInteractionMonitor.axWindowFrame(element),
            bounds.contains(point), rect.contains(bounds), allowed()
        else { return nil }
        var detail = ["role": role]
        if let name = Self.shortTitle(AXHelper.attribute(element, kAXTitleAttribute) as? String) {
            detail["title"] = name
        }
        return allowed() ? detail : nil
    }
}
