import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// What fatfish may read, what macOS lets it read, and how to make it forget. Every switch is the
/// person's own yes or no; nothing here turns itself on.
struct SettingsSheetView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Settings").font(.sheetTitle).foregroundStyle(palette.ink.color)
                Spacer()
                Button("Done") { model.sheet = nil }
                    .buttonStyle(PillButtonStyle())
                    .keyboardShortcut(.cancelAction)
            }

            if isSnapshot {
                sections
            } else {
                ScrollView { sections }
                    .scrollIndicators(.automatic)
            }
            if let notice = model.notice {
                Text(notice).font(.control).foregroundStyle(palette.ink2.color).padding(.top, 10)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 20)
        .frame(
            minWidth: Metric.sheet.width,
            maxWidth: Metric.sheet.width,
            minHeight: Metric.sheet.height,
            maxHeight: isSnapshot ? nil : Metric.sheet.height,
            alignment: .top)
        .background(palette.canvas.color)
        .onDisappear(perform: model.cancelForget)
        .pollPermissions()
    }

    @ViewBuilder private var sections: some View {
        VStack(alignment: .leading, spacing: 0) {
            section("Sources") { SourcesGroup() }
            section("Permissions") { PermissionsGroup() }
            section("Updates") { UpdatesGroup() }
            section("Forget") { ForgetRow() }
        }
    }

    /// A titled group of rows, inset on the surface with a hairline edge.
    private func section(_ title: String, @ViewBuilder rows: () -> some View) -> some View {
        let palette = AppPalette.of(scheme)
        return VStack(alignment: .leading, spacing: 7) {
            Text(title)
                .font(.dayHeader)
                .foregroundStyle(palette.ink3.color)
                .padding(.leading, 14)
                .accessibilityAddTraits(.isHeader)
            GroupedCard(rows: rows)
        }
        .padding(.top, 16)
    }
}

/// A grouped list card inset on the surface with a hairline border.
struct GroupedCard<Rows: View>: View {
    @Environment(\.colorScheme) private var scheme
    @ViewBuilder let rows: Rows

    var body: some View {
        let palette = AppPalette.of(scheme)
        let group = RoundedRectangle(cornerRadius: Metric.groupRadius, style: .continuous)
        VStack(alignment: .leading, spacing: 0) { rows }
            .padding(.horizontal, 14)
            .background(palette.surface.color, in: group)
            .overlay { group.strokeBorder(palette.border.color.opacity(0.75), lineWidth: Metric.hairline) }
    }
}

/// Every capture source row, including the nested Window pictures toggle.
struct SourcesGroup: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        ForEach(Feeder.allCases, id: \.self) { feeder in
            if feeder != Feeder.allCases.first { RowDivider() }
            SourceRow(source: model.source(feeder))
            if feeder == .window {
                RowDivider(indent: subIndent)
                WindowPicturesRow(source: model.source(.window))
            }
        }
    }
}

/// All three macOS permission rows plus the drag-and-drop / reset hint when needed.
struct PermissionsGroup: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        PermissionRow(
            name: "Accessibility", detail: "Reads the front window's text when you capture it",
            allowed: model.permissions.accessibility, permission: .accessibility)
        RowDivider()
        PermissionRow(
            name: "Screen Recording", detail: "Window pictures and /onboard screen sharing",
            allowed: model.permissions.screenRecording, permission: .screenRecording)
        RowDivider()
        PermissionRow(
            name: "Microphone", detail: "Turns what you say in /onboard into words, on this Mac",
            allowed: model.permissions.microphone, permission: .microphone)
        if !model.permissions.allCaptureAllowed {
            RowDivider()
            PermissionDropHintRow()
        }
    }
}

private struct PermissionPollingModifier: ViewModifier {
    @Environment(AppModel.self) private var model
    @Environment(\.isSnapshot) private var isSnapshot
    let active: Bool

    func body(content: Content) -> some View {
        content.task(id: active) {
            // While visible beside System Settings, poll read-only so dropping fatfish.app into
            // a Privacy list flips its row to Allowed in real time.
            guard active, !isSnapshot, !model.isSynthetic else { return }
            while !Task.isCancelled {
                model.refreshPermissionsOnly()
                try? await Task.sleep(for: .seconds(model.permissions.allAllowed ? 5 : 1))
            }
        }
    }
}

extension View {
    func pollPermissions(active: Bool = true) -> some View {
        modifier(PermissionPollingModifier(active: active))
    }
}

/// The hairline between two rows of a group, from where the words start.
struct RowDivider: View {
    @Environment(\.colorScheme) private var scheme
    var indent: CGFloat = 0

    var body: some View {
        AppPalette.of(scheme).line.color.frame(height: Metric.hairline).padding(.leading, indent)
    }
}

/// How far a setting that belongs to the one above it is set in.
let subIndent: CGFloat = 18

/// A row of settings: what it is, a line about it, and its control at the trailing edge.
struct SettingRow<Control: View>: View {
    @Environment(\.colorScheme) private var scheme
    let name: String
    let detail: String
    var indent: CGFloat = 0
    @ViewBuilder let control: Control

    var body: some View {
        let palette = AppPalette.of(scheme)
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(name).font(.controlStrong).foregroundStyle(palette.ink.color)
                Text(detail).font(.quiet).foregroundStyle(palette.ink2.color).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 12)
            control
        }
        .padding(.leading, indent)
        .padding(.vertical, 7)
        .frame(minHeight: 44)
    }
}

struct SourceRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let source: SourceStatus

    var body: some View {
        SettingRow(name: source.feeder.label, detail: source.feeder.summary) {
            Text(state).font(.quiet).foregroundStyle(AppPalette.of(scheme).ink3.color)
            Toggle(source.feeder.label, isOn: Binding(get: { source.isOn }, set: { on in Task { await model.setSource(source.feeder, on: on) } }))
                .toggleStyle(SwitchToggleStyle())
        }
    }

    /// When it last stored something, or why it is not storing now.
    private var state: String {
        switch source.state {
        case .paused: "Paused"
        case .failed: "Stopped"
        case .off: ""
        case .live, .idle, .enabled: source.lastActiveAt.map(model.clock.ago) ?? ""
        }
    }
}

/// Pixels are their own consent, apart from a window's text.
struct WindowPicturesRow: View {
    @Environment(AppModel.self) private var model
    let source: SourceStatus

    var body: some View {
        SettingRow(name: "Window pictures", detail: "Keep a picture beside a window's text", indent: subIndent) {
            Toggle("Window pictures", isOn: Binding(get: { source.imagesEnabled }, set: { on in Task { await model.setWindowImages(on) } }))
                .toggleStyle(SwitchToggleStyle())
        }
        .disabled(!source.isOn)
        .opacity(source.isOn ? 1 : 0.5)
    }
}

struct PermissionRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let name: String
    let detail: String
    let allowed: Bool
    let permission: PermissionProbe.Permission

    var body: some View {
        SettingRow(name: name, detail: detail) {
            if allowed {
                HStack(spacing: 6) {
                    StatusDot(color: AppPalette.of(scheme).live)
                    Text("Allowed").font(.control).foregroundStyle(AppPalette.of(scheme).ink2.color)
                }
            } else if permission == .microphone, model.permissions.microphoneAccess == .notDetermined {
                Button("Allow") { Task { await model.requestMicrophoneAccess() } }
                    .buttonStyle(PillButtonStyle())
            } else {
                HStack(spacing: 8) {
                    if permission.acceptsAppDrop {
                        DraggableAppChip(permission: permission)
                    }
                    Button("Open Settings") { model.openSettings(for: permission) }.buttonStyle(PillButtonStyle())
                }
            }
        }
    }
}

/// Draggable `fatfish.app` pill placed inside each macOS Privacy row that accepts `.app` drops
/// (Accessibility, Screen Recording). Dragging drops the real `.app` file URL into System Settings.
struct DraggableAppChip: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var hovered = false
    let permission: PermissionProbe.Permission

    var body: some View {
        let palette = AppPalette.of(scheme)
        let appURL = model.draggableAppURL
        let icon = PermissionProbe.appIconImage(for: appURL)
        let pill = RoundedRectangle(cornerRadius: Metric.pillRadius, style: .continuous)

        HStack(spacing: 6) {
            Image(nsImage: icon)
                .resizable()
                .interpolation(.high)
                .frame(width: 18, height: 18)
                .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
            Text("Drag app")
                .font(.compactControl)
                .foregroundStyle(palette.ink2.color)
            Image(systemName: "line.3.horizontal")
                .font(.badge)
                .foregroundStyle(palette.ink3.color)
        }
        .padding(.leading, 6)
        .padding(.trailing, 10)
        .frame(height: Metric.controlHeight)
        .background(hovered ? palette.selection.color : palette.canvas.color, in: pill)
        .overlay {
            pill.strokeBorder(
                palette.border.color.opacity(hovered ? 0.95 : 0.65),
                lineWidth: Metric.hairline)
        }
        .overlay {
            if !isSnapshot, let appURL {
                DraggableAppBundleSurface(appURL: appURL, icon: icon) {
                    model.openSettings(for: permission)
                }
            }
        }
        .onHover { hovered = $0 }
        .help("Drag fatfish.app and drop it into macOS System Settings")
        .accessibilityLabel("Drag fatfish.app into System Settings")
    }
}

/// Quiet one-line setup tip at the bottom of Permissions whenever a drop-capable permission is off.
struct PermissionDropHintRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Text("Open Settings, then drag the fatfish icon into the list.")
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                Spacer(minLength: 8)
                Button("Show in Finder") { model.revealAppInFinder() }
                    .buttonStyle(.plain)
                    .font(.quiet)
                    .foregroundStyle(palette.ink2.color)
            }
            if !model.permissions.accessibility {
                HStack(spacing: 8) {
                    Text("Updated fatfish and Accessibility won't turn on?")
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                    Spacer(minLength: 8)
                    Button("Reset Accessibility") { Task { await model.resetAccessibilityPermission() } }
                        .buttonStyle(.plain)
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                }
            }
            if !model.permissions.screenRecording {
                HStack(spacing: 8) {
                    Text("Turned on Screen Recording in System Settings?")
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                    Spacer(minLength: 8)
                    Button("Quit & Reopen") { model.relaunchApp() }
                        .buttonStyle(.plain)
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                    Text("·")
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                    Button("Reset Screen Recording") { Task { await model.resetScreenRecordingPermission() } }
                        .buttonStyle(.plain)
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                }
            }
        }
        .padding(.vertical, 8)
    }
}

/// Opt-in release update checks against GitHub Releases (default OFF for zero-network fresh installs)
/// plus manual check and 1-click SHA-256 verified Update & Relaunch.
struct UpdatesGroup: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        @Bindable var model = model
        SettingRow(name: title, detail: detail) {
            updateControl
        }
        RowDivider()
        SettingRow(
            name: "Check automatically",
            detail: "Check GitHub Releases on startup and once a day (off by default)"
        ) {
            Toggle("Check automatically", isOn: $model.automaticUpdateChecksEnabled)
                .toggleStyle(SwitchToggleStyle())
        }
    }

    private var title: String {
        switch model.updateState {
        case .available(let update), .installing(let update, _):
            "fatfish \(update.version) available"
        default:
            "Version \(model.appVersionString)"
        }
    }

    private var detail: String {
        switch model.updateState {
        case .idle:
            "Checks GitHub Releases only when you ask or turn automatic checks on"
        case .checking:
            "Checking GitHub Releases…"
        case .upToDate(let checkedAt):
            model.isSynthetic ? "Up to date" : "Up to date · checked \(model.clock.ago(checkedAt))"
        case .available(let update):
            "Version \(update.version) is ready. Downloads from GitHub Releases and verifies SHA-256."
        case .installing(_, let stage):
            stage.label
        case .failed(let message):
            message
        }
    }

    @ViewBuilder private var updateControl: some View {
        let palette = AppPalette.of(scheme)
        switch model.updateState {
        case .idle, .upToDate, .failed:
            Button("Check now") { Task { await model.checkForUpdates(manual: true) } }
                .buttonStyle(PillButtonStyle())
        case .checking:
            HStack(spacing: 6) {
                ProgressView().controlSize(.small)
                Text("Checking").font(.quiet).foregroundStyle(palette.ink3.color)
            }
        case .available(let update):
            HStack(spacing: 8) {
                Button("Release notes") { model.openReleaseNotes(for: update) }
                    .buttonStyle(PillButtonStyle())
                Button("Update & Relaunch") { model.installAvailableUpdate() }
                    .buttonStyle(PillButtonStyle(kind: .primary))
            }
        case .installing(_, let stage):
            HStack(spacing: 6) {
                ProgressView().controlSize(.small)
                Text(stage.label).font(.quiet).foregroundStyle(palette.ink3.color)
            }
        }
    }
}

/// Forgetting is for good, so it is shown first and asked twice.
private struct ForgetRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        switch model.forget {
        case .idle:
            SettingRow(name: "Forget everything", detail: "Delete all that fatfish has stored on this Mac. See what would go first.") {
                Button("Preview") { Task { await model.previewForget() } }.buttonStyle(PillButtonStyle())
            }
        case .previewed(let preview):
            SettingRow(name: Self.scopeSummary(preview) + " would be deleted", detail: detail(preview, ending: "Nothing is deleted yet.")) {
                Button("Cancel", action: model.cancelForget).buttonStyle(PillButtonStyle())
                Button("Forget…") { model.confirmForget() }
                    .id("forget-preview")
                    .buttonStyle(PillButtonStyle())
                    .disabled(!preview.hasAnythingToForget)
            }
        case .confirming(let preview):
            SettingRow(name: "Forget " + Self.scopeSummary(preview) + " for good?", detail: detail(preview, ending: "This can't be undone.")) {
                Button("Cancel", action: model.cancelForget).buttonStyle(PillButtonStyle())
                Button("Forget for good") { Task { await model.forgetEverything() } }
                    .id("forget-confirm")
                    .buttonStyle(PillButtonStyle(kind: .danger))
                    .disabled(!model.forgetConfirmArmed)
            }
        case .done(let items):
            SettingRow(name: Self.count(items) + " forgotten", detail: "Backups made before this still hold them, encrypted.") {
                Button("Done", action: model.cancelForget).buttonStyle(PillButtonStyle())
            }
        }
    }

    private static func count(_ items: Int) -> String { items == 1 ? "1 item" : "\(items) items" }

    private static func gapCount(_ gaps: Int) -> String { gaps == 1 ? "1 gap" : "\(gaps) gaps" }

    private static func scopeSummary(_ preview: ForgetPreview) -> String {
        switch (preview.items, preview.gaps) {
        case (0, let g) where g > 0: gapCount(g)
        case (let n, let g) where n > 0 && g > 0: "\(count(n)) and \(gapCount(g))"
        default: count(preview.items)
        }
    }

    private func detail(_ preview: ForgetPreview, ending: String) -> String {
        span(preview) + ending
    }

    private func span(_ preview: ForgetPreview) -> String {
        guard let first = preview.firstAt, let last = preview.lastAt else { return "" }
        let start = model.clock.day(first).lowercasedDay
        let end = model.clock.day(last).lowercasedDay
        return start == end ? "From \(start). " : "From \(start) to \(end). "
    }
}

extension String {
    /// "Today" inside a sentence is "today". "Dec 5" stays as it is.
    fileprivate var lowercasedDay: String { self == "Today" || self == "Yesterday" ? lowercased() : self }
}
