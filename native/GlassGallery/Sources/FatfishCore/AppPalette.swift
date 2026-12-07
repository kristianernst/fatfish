/// An sRGB colour as 0xRRGGBB.
public struct RGB: Hashable, Sendable {
    public let hex: UInt32

    public init(_ hex: UInt32) { self.hex = hex & 0xFFFFFF }

    public var red: UInt8 { UInt8((hex >> 16) & 0xFF) }
    public var green: UInt8 { UInt8((hex >> 8) & 0xFF) }
    public var blue: UInt8 { UInt8(hex & 0xFF) }
}

/// The fatfish colour tokens: cool greys, steel on a primary control, lime for live and done only.
/// Dark is ui/space/tokens.css. Light has no tokens there yet, so it follows Sidekicks' Palette.swift.
public struct AppPalette: Hashable, Sendable {
    /// bg/canvas: the page.
    public let canvas: RGB
    /// bg/surface: the chrome around the page.
    public let surface: RGB
    /// bg/panel: a raised row or card.
    public let panel: RGB
    /// bg/elevated: a sheet, and the solid stand-in for glass when transparency is reduced.
    public let elevated: RGB
    /// border/subtle and border/default.
    public let line: RGB
    public let border: RGB
    /// text/primary, text/secondary, text/tertiary.
    public let ink: RGB
    public let ink2: RGB
    public let ink3: RGB
    /// icon/default and icon/muted.
    public let icon: RGB
    public let iconMuted: RGB
    /// accent/control and the words on it: a primary button, never a selection.
    public let control: RGB
    public let onControl: RGB
    /// accent/control-soft: the selected row. A grey fill, no ring.
    public let selection: RGB
    /// status/live: capture running, or a step done.
    public let live: RGB

    public static let dark = AppPalette(
        canvas: RGB(0x080808), surface: RGB(0x0A0A0A), panel: RGB(0x1A1A1A), elevated: RGB(0x121212),
        line: RGB(0x1A1A1A), border: RGB(0x2E2E2E),
        ink: RGB(0xE8E8E8), ink2: RGB(0x8A8A8A), ink3: RGB(0x858585), icon: RGB(0xB0B0B0), iconMuted: RGB(0x6B6B6B),
        control: RGB(0xA8B0B8), onControl: RGB(0x080808), selection: RGB(0x2A3036), live: RGB(0xB8CC7A))

    public static let light = AppPalette(
        canvas: RGB(0xFCFCFC), surface: RGB(0xF5F5F5), panel: RGB(0xECECEC), elevated: RGB(0xFFFFFF),
        line: RGB(0xE7E7E7), border: RGB(0xD6D6D6),
        ink: RGB(0x171717), ink2: RGB(0x555555), ink3: RGB(0x6B6B6B), icon: RGB(0x555555), iconMuted: RGB(0x808080),
        control: RGB(0x343C44), onControl: RGB(0xFCFCFC), selection: RGB(0xECECEC), live: RGB(0x5F7128))
}
