/// An sRGB colour as 0xRRGGBB.
public struct RGB: Hashable, Sendable {
    public let hex: UInt32

    public init(_ hex: UInt32) { self.hex = hex & 0xFFFFFF }

    public var red: Double { Double((hex >> 16) & 0xFF) / 255 }
    public var green: Double { Double((hex >> 8) & 0xFF) / 255 }
    public var blue: Double { Double(hex & 0xFF) / 255 }
}

/// The fatfish colour tokens: pure white or calm soft graphite under Liquid Glass, monochrome
/// controls, lime for live and done only, amber when something needs the person, crimson for the
/// one step that deletes for good. Every text tier clears 4.5:1 on every surface and every
/// indicator clears 3:1 (WCAG 2.1 AA), checked in DesignTokensGuardTests.
public struct AppPalette: Hashable, Sendable {
    /// The window and the reading column.
    public let canvas: RGB
    /// One step up: the timeline, a group of settings, the note editor.
    public let surface: RGB
    /// A tile, a hovered row.
    public let panel: RGB
    /// Glass's tint, and its solid stand-in when transparency is reduced.
    public let elevated: RGB
    public let line: RGB
    public let border: RGB
    /// A switch's track while it is off.
    public let trackOff: RGB
    /// Primary, secondary and tertiary text.
    public let ink: RGB
    public let ink2: RGB
    public let ink3: RGB
    public let icon: RGB
    /// A primary button and the words on it, and a switch that is on. Never a selection.
    public let control: RGB
    public let onControl: RGB
    /// The selected row.
    public let selection: RGB
    /// Capture running, or a step done.
    public let live: RGB
    /// Something needs the person.
    public let attention: RGB
    /// The button that deletes for good, and nothing else.
    public let danger: RGB

    public init(
        canvas: RGB, surface: RGB, panel: RGB, elevated: RGB, line: RGB, border: RGB, trackOff: RGB,
        ink: RGB, ink2: RGB, ink3: RGB, icon: RGB, control: RGB, onControl: RGB, selection: RGB,
        live: RGB, attention: RGB, danger: RGB
    ) {
        self.canvas = canvas
        self.surface = surface
        self.panel = panel
        self.elevated = elevated
        self.line = line
        self.border = border
        self.trackOff = trackOff
        self.ink = ink
        self.ink2 = ink2
        self.ink3 = ink3
        self.icon = icon
        self.control = control
        self.onControl = onControl
        self.selection = selection
        self.live = live
        self.attention = attention
        self.danger = danger
    }

    /// Amber for one scheme, for AppKit callers that know only whether the appearance is dark.
    public static func attention(dark: Bool) -> RGB { dark ? Self.dark.attention : Self.light.attention }

    /// The same palette under Increase Contrast: every edge and text tier one step stronger.
    public var increasedContrast: AppPalette {
        AppPalette(
            canvas: canvas, surface: surface, panel: panel, elevated: elevated, line: border, border: ink3,
            trackOff: trackOff, ink: ink, ink2: ink, ink3: ink2, icon: ink, control: control, onControl: onControl,
            selection: selection, live: live, attention: attention, danger: danger)
    }

    /// Calm soft graphite: a lifted ground, never pitch black.
    public static let dark = AppPalette(
        canvas: RGB(0x1B1C20), surface: RGB(0x222429), panel: RGB(0x2A2D33), elevated: RGB(0x25272D),
        line: RGB(0x2E3037), border: RGB(0x3D4049), trackOff: RGB(0x767985),
        ink: RGB(0xF3F4F6), ink2: RGB(0xB8BCC6), ink3: RGB(0xA2A6B2), icon: RGB(0xC2C6D0),
        control: RGB(0xF3F4F6), onControl: RGB(0x1B1C20), selection: RGB(0x31343C),
        live: RGB(0xB5E061), attention: RGB(0xF5B544), danger: RGB(0xC8323A))

    /// Pure white.
    public static let light = AppPalette(
        canvas: RGB(0xFFFFFF), surface: RGB(0xF7F8FA), panel: RGB(0xEFF1F5), elevated: RGB(0xFFFFFF),
        line: RGB(0xEAECEF), border: RGB(0xD5D9E2), trackOff: RGB(0x767A86),
        ink: RGB(0x14151A), ink2: RGB(0x525663), ink3: RGB(0x5E6270), icon: RGB(0x525663),
        control: RGB(0x1C1E24), onControl: RGB(0xFFFFFF), selection: RGB(0xE6E9F0),
        live: RGB(0x4D7C0F), attention: RGB(0xB45309), danger: RGB(0xB8242D))
}
