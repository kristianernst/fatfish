/// An sRGB colour as 0xRRGGBB.
public struct RGB: Hashable, Sendable {
    public let hex: UInt32

    public init(_ hex: UInt32) { self.hex = hex & 0xFFFFFF }

    public var red: Double { Double((hex >> 16) & 0xFF) / 255 }
    public var green: Double { Double((hex >> 8) & 0xFF) / 255 }
    public var blue: Double { Double(hex & 0xFF) / 255 }
}

/// The fatfish colour tokens: cool greys, steel on a primary control, lime for live and done only,
/// crimson for the one step that deletes for good. Dark keeps ui/space/tokens.css's lime (#B8CC7A)
/// and steel, on a charcoal canvas instead of its near-black. Light has no tokens there yet: it is
/// the same steps on cool paper, with a deeper lime that keeps 3:1 against white.
public struct AppPalette: Hashable, Sendable {
    /// The window and the reading column.
    public let canvas: RGB
    /// One step up: the timeline, a card, a group of settings.
    public let surface: RGB
    /// A tile, a hovered row, a quiet button.
    public let panel: RGB
    /// Glass's tint, and its solid stand-in when transparency is reduced.
    public let elevated: RGB
    public let line: RGB
    public let border: RGB
    /// Primary, secondary and tertiary text.
    public let ink: RGB
    public let ink2: RGB
    public let ink3: RGB
    public let icon: RGB
    /// A primary button and the words on it. Never a selection.
    public let control: RGB
    public let onControl: RGB
    /// The selected row.
    public let selection: RGB
    /// Capture running, or a step done.
    public let live: RGB
    /// The button that deletes for good, and nothing else.
    public let danger: RGB

    /// Something needs the person.
    public static let attention = RGB(0xF59E0B)

    public static let dark = AppPalette(
        canvas: RGB(0x121316), surface: RGB(0x17191D), panel: RGB(0x1E2126), elevated: RGB(0x1A1C21), line: RGB(0x22252B),
        border: RGB(0x30333A), ink: RGB(0xE6E8EC), ink2: RGB(0xA0A4AC), ink3: RGB(0x8A8F98), icon: RGB(0xB4B8C0),
        control: RGB(0xA8B0B8), onControl: RGB(0x121316), selection: RGB(0x25282E), live: RGB(0xB8CC7A), danger: RGB(0xB8424A))

    public static let light = AppPalette(
        canvas: RGB(0xFBFBFD), surface: RGB(0xF3F4F6), panel: RGB(0xEAECEF), elevated: RGB(0xFFFFFF), line: RGB(0xE3E5E9),
        border: RGB(0xD3D6DC), ink: RGB(0x16171A), ink2: RGB(0x4E525A), ink3: RGB(0x62666F), icon: RGB(0x50545C),
        control: RGB(0x343C44), onControl: RGB(0xFBFBFD), selection: RGB(0xE6E8EC), live: RGB(0x768C3B), danger: RGB(0xB4323C))
}
