/// An sRGB colour as 0xRRGGBB.
public struct RGB: Hashable, Sendable {
    public let hex: UInt32

    public init(_ hex: UInt32) { self.hex = hex & 0xFFFFFF }

    public var red: Double { Double((hex >> 16) & 0xFF) / 255 }
    public var green: Double { Double((hex >> 8) & 0xFF) / 255 }
    public var blue: Double { Double(hex & 0xFF) / 255 }
}

/// The fatfish colour tokens: cool greys, steel on a primary control, lime for live and done only.
/// Dark is ui/space/tokens.css. Light has no tokens there yet, so it follows the FAT-28 gallery.
public struct AppPalette: Hashable, Sendable {
    /// The page.
    public let canvas: RGB
    /// A raised row or card.
    public let panel: RGB
    /// A sheet, and the solid stand-in for glass when transparency is reduced.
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
    /// The selected row: a grey fill, no ring.
    public let selection: RGB

    /// Capture running, or a step done. The same lime on light and dark.
    public static let live = RGB(0x84CC16)
    /// Something needs the person.
    public static let attention = RGB(0xF59E0B)

    public static let dark = AppPalette(
        canvas: RGB(0x080808), panel: RGB(0x1A1A1A), elevated: RGB(0x121212), line: RGB(0x1A1A1A), border: RGB(0x2E2E2E),
        ink: RGB(0xE8E8E8), ink2: RGB(0x8A8A8A), ink3: RGB(0x858585), icon: RGB(0xB0B0B0),
        control: RGB(0xA8B0B8), onControl: RGB(0x080808), selection: RGB(0x2A3036))

    public static let light = AppPalette(
        canvas: RGB(0xFCFCFC), panel: RGB(0xECECEC), elevated: RGB(0xFFFFFF), line: RGB(0xE7E7E7), border: RGB(0xD6D6D6),
        ink: RGB(0x171717), ink2: RGB(0x555555), ink3: RGB(0x6B6B6B), icon: RGB(0x555555),
        control: RGB(0x343C44), onControl: RGB(0xFCFCFC), selection: RGB(0xECECEC))
}
