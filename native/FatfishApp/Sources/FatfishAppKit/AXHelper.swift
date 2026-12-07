import ApplicationServices

/// Shared Accessibility attribute helpers used by window capture and `/onboard` focus monitoring.
package enum AXHelper {
    package static func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
        var value: AnyObject?
        return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
    }

    /// A Core Foundation type passes any Swift cast, so the type is checked by its id.
    package static func element(_ object: AnyObject?) -> AXUIElement? {
        guard let object, CFGetTypeID(object) == AXUIElementGetTypeID() else { return nil }
        return unsafeDowncast(object, to: AXUIElement.self)
    }

    package static func isSecure(role: AnyObject?, subrole: AnyObject?) -> Bool {
        subrole as? String == kAXSecureTextFieldSubrole || role as? String == "AXSecureTextField"
    }

    package static func isSecure(_ element: AXUIElement) -> Bool {
        isSecure(role: attribute(element, kAXRoleAttribute), subrole: attribute(element, kAXSubroleAttribute))
    }
}
