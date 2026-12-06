import FatfishCore
import SwiftUI

/// The FAT-28 orb review plates, drawn by ImageRenderer at 2x (Snapshot.swift): the four directions,
/// the states with the note capsule, and a whole desktop with the notes sheet. Every frame is pinned
/// to `DreamyOrb.still`, so a plate redraws the same.
enum OrbPlate: String, CaseIterable {
    case macro
    case states
    case desktop

    var size: CGSize { self == .desktop ? CGSize(width: 1280, height: 800) : CGSize(width: 1280, height: 720) }

    func file(_ scheme: ColorScheme) -> String { "orb-\(rawValue)-\(scheme == .dark ? "dark" : "light").png" }

    func view(_ scheme: ColorScheme) -> some View {
        Group {
            switch self {
            case .macro: MacroPlate()
            case .states: StatesPlate()
            case .desktop: DesktopPlate()
            }
        }
        .frame(width: size.width, height: size.height)
        .environment(\.colorScheme, scheme)
        .environment(\.drawnByImageRenderer, true)
    }
}

private let still = DreamyOrb.still

private struct MacroPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        PlateFrame(
            title: "Orb, four directions",
            detail: "Each core is a compiled Metal shader inside native Liquid Glass. 160 pt macro above, 42 pt actual size below, listening."
        ) {
            HStack(alignment: .top, spacing: 16) {
                ForEach(OrbDirection.allCases, id: \.self) { direction in
                    VStack(alignment: .leading, spacing: 10) {
                        Swatch(.studio) { DreamyOrb(direction: direction, phase: .listening, diameter: 160, time: still) }
                            .frame(height: 380)
                        HStack(spacing: 10) {
                            Swatch(.busy) { DreamyOrb(direction: direction, phase: .listening, time: still) }
                            Swatch(.studio) { DreamyOrb(direction: direction, phase: .listening, time: still) }
                        }
                        .frame(height: 112)
                        HStack(spacing: 8) {
                            Text("\(direction.number)  \(direction.title)").font(.system(size: 12, weight: .medium))
                            if direction == .recommended { Tag("Recommended") }
                        }
                        .frame(height: 18)
                        .padding(.top, 4)
                        Text(direction.note).font(.system(size: 11)).foregroundStyle(palette.ink2.color)
                    }
                }
            }
        }
    }
}

private struct StatesPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        let direction = OrbDirection.recommended
        PlateFrame(
            title: "Orb states, \(direction.title)",
            detail: "Each state reads in one still frame. Below, the 34 pt note capsule in native glass over a dark editor and a white document."
        ) {
            VStack(alignment: .leading, spacing: 22) {
                HStack(alignment: .top, spacing: 16) {
                    ForEach(OrbPhase.allCases, id: \.self) { phase in
                        VStack(alignment: .leading, spacing: 6) {
                            Swatch(.studio) { DreamyOrb(direction: direction, phase: phase, diameter: 120, time: still) }
                                .frame(height: 196)
                                .padding(.bottom, 4)
                            Text(phase.label).font(.system(size: 12, weight: .medium))
                            Text(phase.note).font(.system(size: 11)).foregroundStyle(palette.ink2.color)
                        }
                    }
                }
                HStack(spacing: 16) {
                    ForEach([Backdrop.darkEditor, .whiteDocument], id: \.self) { backdrop in
                        TopClip { BackdropView(backdrop: backdrop).padding(.top, -48) }
                            .frame(height: 316)
                            .overlay(alignment: .topTrailing) {
                                OrbHUD(direction: direction, phase: .constant(.listening), surface: .constant(.capsule),
                                       brief: .constant(SyntheticGalleryData.brief), time: still)
                                    .padding(14)
                            }
                            .overlay(alignment: .bottomTrailing) {
                                HStack(spacing: 12) {
                                    ForEach(OrbPhase.allCases, id: \.self) { DreamyOrb(direction: direction, phase: $0, time: still) }
                                }
                                .padding(14)
                            }
                            .clipShape(.rect(cornerRadius: 16))
                            .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(palette.border.color, lineWidth: 0.5) }
                    }
                }
            }
        }
    }
}

/// A whole screen: menu bar, the person's windows, the edge hue, and the orb opened into its sheet.
private struct DesktopPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let dark = scheme == .dark
        let phase: OrbPhase = dark ? .writing : .listening
        ZStack(alignment: .topLeading) {
            LinearGradient(
                colors: dark
                    ? [Color(red: 0.07, green: 0.08, blue: 0.10), Color(red: 0.12, green: 0.13, blue: 0.15)]
                    : [Color(red: 0.90, green: 0.91, blue: 0.93), Color(red: 0.83, green: 0.85, blue: 0.88)],
                startPoint: .topLeading, endPoint: .bottomTrailing)
            if dark {
                AppWindow(title: "refresh_test.rs — fatfish") { BackdropView(backdrop: .darkEditor).padding(.top, -40) }
                    .frame(width: 860, height: 560)
                    .offset(x: 44, y: 52)
                AppWindow(title: "Terminal — cargo test auth") { TerminalLines() }
                    .frame(width: 640, height: 286)
                    .offset(x: 330, y: 470)
            } else {
                AppWindow(title: "Minutes — Notes") { BackdropView(backdrop: .whiteDocument).padding(.top, -44) }
                    .frame(width: 800, height: 690)
                    .offset(x: 64, y: 56)
            }
            DreamyEdgeHue(phase: phase, time: still)
            MenuBar()
            OrbHUD(direction: .recommended, phase: .constant(phase), surface: .constant(.sheet),
                   brief: .constant(SyntheticGalleryData.brief), time: still)
                .padding(.top, 38)
                .padding(.trailing, 18)
                .frame(maxWidth: .infinity, alignment: .topTrailing)
        }
        .clipped()
    }
}

private struct PlateFrame<Content: View>: View {
    @Environment(\.colorScheme) private var scheme
    let title: String
    let detail: String
    @ViewBuilder let content: Content

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 22) {
            HStack(alignment: .firstTextBaseline) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.system(size: 13, weight: .semibold)).foregroundStyle(palette.ink.color)
                    Text(detail).font(.system(size: 11)).foregroundStyle(palette.ink2.color)
                }
                Spacer()
                Text("FAT-28 · orb · \(scheme == .dark ? "dark" : "light")")
                    .font(.system(size: 10.5, design: .monospaced))
                    .foregroundStyle(palette.ink3.color)
            }
            content
        }
        .tracking(-0.1)
        .foregroundStyle(palette.ink.color)
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(palette.surface.color)
    }
}

/// A rounded ground for an orb: a studio sweep with a faint dot grid (so the glass has something to
/// bend), or a busy patch of someone's work: code in dark, a printed page in light.
private struct Swatch<Content: View>: View {
    enum Ground { case studio, busy }

    @Environment(\.colorScheme) private var scheme
    let ground: Ground
    @ViewBuilder let content: Content

    init(_ ground: Ground, @ViewBuilder content: () -> Content) {
        self.ground = ground
        self.content = content()
    }

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(alignment: .topLeading) { fill(dark: scheme == .dark) }
            .clipShape(.rect(cornerRadius: 16))
            .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(AppPalette.of(scheme).border.color, lineWidth: 0.5) }
    }

    @ViewBuilder private func fill(dark: Bool) -> some View {
        switch ground {
        case .studio:
            RadialGradient(
                colors: dark ? [Color(red: 0.13, green: 0.135, blue: 0.145), Color(red: 0.04, green: 0.042, blue: 0.048)]
                    : [.white, Color(red: 0.88, green: 0.89, blue: 0.905)],
                center: UnitPoint(x: 0.5, y: 0.4), startRadius: 0, endRadius: 280)
                .overlay {
                    Canvas { context, size in
                        for x in stride(from: 6.0, through: size.width, by: 12) {
                            for y in stride(from: 6.0, through: size.height, by: 12) {
                                context.fill(Path(ellipseIn: CGRect(x: x - 0.6, y: y - 0.6, width: 1.2, height: 1.2)),
                                             with: .color(dark ? .white.opacity(0.07) : .black.opacity(0.08)))
                            }
                        }
                    }
                }
        case .busy:
            if dark { CodeLines() } else { PaperLines() }
        }
    }
}

/// Clips something larger than itself, from the top: a backdrop lays out taller than any swatch.
private struct TopClip<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        Color.clear.overlay(alignment: .top) { content }.clipped()
    }
}

private struct CodeLines: View {
    private static let lines: [(String, Color)] = [
        ("fn refresh_fires_once() {", Color(red: 1, green: 0.48, blue: 0.70)),
        ("    let mut clock = ManualClock::at(EPOCH);", Color(red: 0.80, green: 0.84, blue: 0.90)),
        ("    let session = Session::with(\"synthetic\");", Color(red: 0.99, green: 0.76, blue: 0.36)),
        ("    clock.advance(Duration::from_secs(3600));", Color(red: 0.80, green: 0.84, blue: 0.90)),
        ("    assert!(session.needs_refresh());", Color(red: 0.80, green: 0.84, blue: 0.90)),
        ("}", Color(red: 1, green: 0.48, blue: 0.70)),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Self.lines.indices, id: \.self) { Text(Self.lines[$0].0).foregroundStyle(Self.lines[$0].1) }
        }
        .font(.system(size: 9.5, design: .monospaced))
        .lineLimit(1)
        .padding(10)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Color(red: 0.05, green: 0.07, blue: 0.09))
    }
}

private struct PaperLines: View {
    var body: some View {
        Text("The harbour committee met on the second floor of the old customs house, where the windows face the water and the radiators knock. Nobody could find last season's ledger.")
            .font(.system(size: 10.5, design: .serif))
            .lineSpacing(3)
            .foregroundStyle(.black)
            .padding(10)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(.white)
    }
}

private struct Tag: View {
    @Environment(\.colorScheme) private var scheme
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        let palette = AppPalette.of(scheme)
        Text(text)
            .font(.system(size: 10, weight: .medium))
            .foregroundStyle(palette.ink2.color)
            .padding(.horizontal, 7)
            .frame(height: 18)
            .background(palette.selection.color, in: .capsule)
    }
}

/// Another app's window: grey traffic lights, a title, and its own pixels.
private struct AppWindow<Content: View>: View {
    @Environment(\.colorScheme) private var scheme
    let title: String
    @ViewBuilder let content: Content

    var body: some View {
        let dark = scheme == .dark
        VStack(spacing: 0) {
            ZStack {
                HStack(spacing: 8) {
                    ForEach(0..<3, id: \.self) { _ in Circle().fill(Color(white: dark ? 0.3 : 0.78)).frame(width: 12, height: 12) }
                    Spacer()
                }
                Text(title).font(.system(size: 12, weight: .medium)).foregroundStyle(Color(white: dark ? 0.62 : 0.4))
            }
            .padding(.horizontal, 14)
            .frame(height: 30)
            .background(dark ? Color(red: 0.11, green: 0.12, blue: 0.135) : Color(red: 0.95, green: 0.95, blue: 0.96))
            TopClip { content }
        }
        .clipShape(.rect(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color(white: dark ? 1 : 0, opacity: 0.12), lineWidth: 0.5) }
        .shadow(color: .black.opacity(dark ? 0.5 : 0.18), radius: 30, y: 14)
    }
}

private struct TerminalLines: View {
    private static let lines = [
        "$ cargo test auth",
        "    Finished `test` profile in 4.21s",
        "     Running unittests src/lib.rs",
        "running 12 tests",
        "test auth::clock::advance_moves_now ... ok",
        "test auth::refresh_fires_once_the_token_is_stale ... ok",
        "test auth::refresh_waits_while_fresh ... ok",
        "test result: ok. 12 passed; 0 failed; finished in 0.38s",
        "$ ",
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Self.lines, id: \.self) { line in
                Text(line).foregroundStyle(line.hasSuffix("ok") || line.hasPrefix("test result") ? Color(red: 0.55, green: 0.8, blue: 0.55) : Color(white: 0.8))
            }
        }
        .font(.system(size: 12, design: .monospaced))
        .lineLimit(1)
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Color(red: 0.06, green: 0.065, blue: 0.075))
    }
}

private struct MenuBar: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let ink = scheme == .dark ? Color.white : Color.black
        HStack(spacing: 18) {
            Text("Editor").fontWeight(.semibold)
            ForEach(["File", "Edit", "View", "Go", "Window", "Help"], id: \.self) { Text($0) }
            Spacer()
            Image(systemName: "fish")
            Text("Mon 30 Nov  09:41")
        }
        .font(.system(size: 13))
        .foregroundStyle(ink.opacity(0.85))
        .padding(.horizontal, 16)
        .frame(height: 26)
        .background(ink.opacity(0.06))
        .background(.ultraThinMaterial)
    }
}
