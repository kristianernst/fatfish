import FatfishCore
import InterviewProtocol
import SwiftUI

// The `/onboard` plates Snapshot.swift writes, over the made-up walkthrough. Like every plate
// they are drawn by ImageRenderer: nothing is put on screen and nothing on screen is read.

/// `/onboard` in the window, under the toolbar's stand-in, with one guess opened.
struct OnboardInAppPlate: View {
    var body: some View {
        VStack(spacing: 0) {
            ToolbarStandIn()
            OnboardView(selection: "s2")
        }
        .frame(width: Metric.window.width, height: Metric.window.height)
    }
}

/// Both approval states use invented account data. Never load a profile or
/// launch the helper while rendering the interface.
struct InterviewAssistantPlate: View {
    @Environment(AppModel.self) private var model
    let connected: Bool

    var body: some View {
        InterviewAssistantSheet(onboard: model.onboard, preview: preview())
            .background { WindowBackdrop(surface: .sheet) }
    }

    private func preview() -> InterviewAssistant {
        let assistant = InterviewAssistant(onboard: model.onboard)
        if connected {
            let profile = InterviewAccount(id: UUID(), name: "Personal", state: .connected)
            assistant.accounts = [profile]
            assistant.selected = profile.id
            assistant.models = [InterviewModel(id: "fixture", name: "Example model")]
            assistant.model = "fixture"
        }
        return assistant
    }
}

/// A whole display, rounded 16 pt at all four corners on the black of its bezel: the person's
/// windows, the edge glow, and the orb opened into its capsule and sheet. The capsule and the
/// sheet both cross a white page.
struct OnboardHUDPlate: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let dark = scheme == .dark
        ZStack(alignment: .topLeading) {
            LinearGradient(
                colors: dark ? [RGB(0x111318).color, RGB(0x1E2126).color] : [RGB(0xE6E8ED).color, RGB(0xD3D8E0).color],
                startPoint: .topLeading, endPoint: .bottomTrailing)
            window(dark ? .code : .paymentForm, dark ? "lens.rs — fatfish" : "Checkout redesign — payment step", width: 760)
                .offset(x: 44, y: 250)
            // A white page under the orb in both schemes: where a dark capsule has to hold its own.
            window(.document, "RFC 0042: Brief objects", width: 700).environment(\.colorScheme, .light).offset(x: 520, y: 54)
            MenuBarStandIn()
            DreamyEdgeHue(isCaptureActive: model.onboard.showsCaptureGlow)
            OrbHUD(openApp: {})
                .padding(.top, 26 + Metric.orbInset)
                .padding(.trailing, Metric.orbInset + 8)
                .frame(maxWidth: .infinity, alignment: .topTrailing)
        }
        .frame(width: 1280, height: 800)
        // A circular arc, as the edge glow's shader turns each corner.
        .clipShape(.rect(cornerRadius: EdgeGlow.cornerRadius, style: .circular))
        .background(.black)
    }

    private func window(_ picture: SyntheticFatfishData.Picture, _ title: String, width: CGFloat) -> some View {
        let frame = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        return MiniWindow(picture: picture, title: title)
            .frame(width: width)
            .clipShape(frame)
            .overlay { frame.strokeBorder(Color.black.opacity(0.18), lineWidth: Metric.hairline) }
            .compositingGroup()
            .shadow(color: .black.opacity(0.3), radius: 24, y: 12)
    }
}

/// The menu bar of the made-up desktop. These are another app's menus, so nothing here reads the palette.
private struct MenuBarStandIn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let ink = scheme == .dark ? Color.white : Color.black
        HStack(spacing: 18) {
            Text("Browser").fontWeight(.semibold)
            ForEach(["File", "Edit", "View", "History", "Window", "Help"], id: \.self) { Text($0) }
            Spacer()
            Image(systemName: "fish")
            Text(model.clock.time(model.clock.now()))
        }
        .font(.control)
        .foregroundStyle(ink.opacity(0.85))
        .padding(.horizontal, 16)
        .frame(height: 26)
        .background(ink.opacity(0.06))
        .background(.ultraThinMaterial)
    }
}

/// Each thing `/onboard` says when it cannot do something, or leaves something out, as the window
/// shows it, two to a row with each row's cards one height. Paused has a plate of its own.
struct OnboardEdgeStatesPlate: View {
    @Environment(\.colorScheme) private var scheme

    private static let rows: [[(caption: String, notice: OnboardNotice)]] = [
        [("The microphone is denied", .textOnly), ("Screen Recording is missing", .screenRecordingMissing)],
        [("Accessibility is off", .accessibilityMissing), ("Quitting with a draft", .draftLostOnQuit)],
        [("A secret came into view", .secretDetected), ("An excluded app came to the front", .notShareable(app: "Passwords"))],
    ]

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 22) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Explain a task").font(.sheetTitle).foregroundStyle(palette.ink.color)
                Text("/onboard").font(.quiet).foregroundStyle(palette.ink3.color)
            }
            ForEach(Self.rows.indices, id: \.self) { row in
                HStack(alignment: .top, spacing: 20) {
                    ForEach(Self.rows[row], id: \.caption) { state in
                        VStack(alignment: .leading, spacing: 7) {
                            Text(state.caption).font(.dayHeader).foregroundStyle(palette.ink3.color)
                            OnboardNoticeCard(notice: state.notice, dismiss: {})
                        }
                        .frame(width: 360)
                    }
                }
                // Each row as tall as its tallest card, and no taller.
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(40)
        .background(palette.surface.color)
    }
}
