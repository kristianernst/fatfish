import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// First-time setup inside the fatfish window:
/// 1. Create the encrypted journal (on explicit user click — never silently at launch).
/// 2. Grant optional macOS permissions by dragging the `fatfish.app` icon straight into System Settings.
/// 3. Choose which sources to enable (every switch starts off).
struct FirstRunSetupView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let palette = AppPalette.of(scheme)
        let step = model.activeSetupStep
        let card = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)

        ZStack {
            palette.canvas.color.ignoresSafeArea()
            VStack(alignment: .leading, spacing: 0) {
                header(step: step)
                stepIndicator(active: step)
                    .padding(.top, 16)
                Group {
                    switch step {
                    case .journal: journalStep
                    case .permissions: permissionsStep
                    case .sources: sourcesStep
                    }
                }
                .padding(.top, 18)
                footer(step: step)
                    .padding(.top, 20)
            }
            .padding(28)
            .frame(width: 600)
            .background(palette.elevated.color, in: card)
            .overlay { card.strokeBorder(palette.border.color.opacity(0.75), lineWidth: Metric.hairline) }
            .shadow(color: .black.opacity(scheme == .dark ? 0.35 : 0.08), radius: 22, y: 8)
            .padding(32)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: step) {
            // While on the Permissions step, poll read-only every second so dropping fatfish.app
            // into System Settings flips each row to Allowed in real time.
            guard step == .permissions, !isSnapshot, !model.isSynthetic else { return }
            while !Task.isCancelled {
                model.refreshPermissionsOnly()
                try? await Task.sleep(for: .seconds(model.permissions.allAllowed ? 5 : 1))
            }
        }
    }

    private func header(step: AppModel.SetupStep) -> some View {
        let palette = AppPalette.of(scheme)
        let icon = PermissionProbe.appIconImage(for: model.draggableAppURL)
        return HStack(spacing: 14) {
            Image(nsImage: icon)
                .resizable()
                .interpolation(.high)
                .frame(width: 44, height: 44)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            VStack(alignment: .leading, spacing: 3) {
                Text(title(for: step))
                    .font(.readingTitle)
                    .foregroundStyle(palette.ink.color)
                Text(subtitle(for: step))
                    .font(.control)
                    .foregroundStyle(palette.ink2.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func stepIndicator(active: AppModel.SetupStep) -> some View {
        let palette = AppPalette.of(scheme)
        let labels: [(AppModel.SetupStep, String)] = [
            (.journal, "1. Journal"),
            (.permissions, "2. Permissions"),
            (.sources, "3. Sources"),
        ]
        return HStack(spacing: 8) {
            ForEach(labels, id: \.0) { step, label in
                let isCurrent = step == active
                let isDone = step.rawValue < active.rawValue
                HStack(spacing: 5) {
                    if isDone {
                        StatusDot(color: palette.live)
                    }
                    Text(label)
                        .font(.compactControl)
                        .foregroundStyle(isCurrent ? palette.ink.color : palette.ink3.color)
                }
                .padding(.horizontal, 10)
                .frame(height: Metric.compactControlHeight)
                .background(
                    isCurrent ? palette.selection.color : palette.surface.color,
                    in: .rect(cornerRadius: Metric.pillRadius))
                .overlay {
                    RoundedRectangle(cornerRadius: Metric.pillRadius)
                        .strokeBorder(
                            palette.border.color.opacity(isCurrent ? 0.85 : 0.45),
                            lineWidth: Metric.hairline)
                }
            }
            Spacer(minLength: 0)
        }
    }

    private var journalStep: some View {
        let palette = AppPalette.of(scheme)
        return VStack(alignment: .leading, spacing: 10) {
            groupedCard {
                SettingRow(
                    name: "Encrypted key",
                    detail: "~/.config/fatfish/agents.key — owner-only (0600), excluded from Time Machine"
                ) { EmptyView() }
                RowDivider()
                SettingRow(
                    name: "Encrypted journal",
                    detail: "~/.local/share/fatfish/agents/ — SQLCipher, stays only on this Mac"
                ) { EmptyView() }
                RowDivider()
                SettingRow(
                    name: "Capture starts off",
                    detail: "Nothing is recorded until you explicitly turn a source on"
                ) { EmptyView() }
            }
            if let error = model.setupError {
                Text(error)
                    .font(.control)
                    .foregroundStyle(palette.ink2.color)
                    .padding(.top, 4)
            }
        }
    }

    private var permissionsStep: some View {
        groupedCard {
            PermissionRow(
                name: "Accessibility",
                detail: "Reads the front window's text when you capture it",
                allowed: model.permissions.accessibility,
                permission: .accessibility)
            RowDivider()
            PermissionRow(
                name: "Screen Recording",
                detail: "Window pictures and /onboard screen sharing",
                allowed: model.permissions.screenRecording,
                permission: .screenRecording)
            RowDivider()
            PermissionRow(
                name: "Microphone",
                detail: "Turns what you say in /onboard into words, on this Mac",
                allowed: model.permissions.microphone,
                permission: .microphone)
            if !model.permissions.allCaptureAllowed {
                RowDivider()
                PermissionDropHintRow()
            }
        }
    }

    private var sourcesStep: some View {
        let content = groupedCard {
            ForEach(Feeder.allCases, id: \.self) { feeder in
                if feeder != Feeder.allCases.first { RowDivider() }
                SourceRow(source: model.source(feeder))
                if feeder == .window {
                    RowDivider(indent: subIndent)
                    WindowPicturesRow(source: model.source(.window))
                }
            }
        }
        return Group {
            if isSnapshot {
                content
            } else {
                ScrollView { content }
                    .frame(maxHeight: 350)
                    .scrollIndicators(.automatic)
            }
        }
    }

    private func footer(step: AppModel.SetupStep) -> some View {
        HStack(spacing: 10) {
            switch step {
            case .journal:
                Spacer(minLength: 0)
                Button(model.isInitializing ? "Setting up…" : "Set up fatfish") {
                    Task { await model.initializeJournal() }
                }
                .buttonStyle(PillButtonStyle(kind: .primary))
                .disabled(model.isInitializing)
            case .permissions:
                Spacer(minLength: 0)
                if !model.permissions.allCaptureAllowed {
                    Button("Skip for now") { model.setupStep = .sources }
                        .buttonStyle(PillButtonStyle())
                }
                Button("Continue") { model.setupStep = .sources }
                    .buttonStyle(PillButtonStyle(kind: .primary))
            case .sources:
                Button("Back") { model.setupStep = .permissions }
                    .buttonStyle(PillButtonStyle())
                Spacer(minLength: 0)
                Button("Start using fatfish") { model.finishSetup() }
                    .buttonStyle(PillButtonStyle(kind: .primary))
            }
        }
    }

    private func groupedCard(@ViewBuilder rows: () -> some View) -> some View {
        let palette = AppPalette.of(scheme)
        let group = RoundedRectangle(cornerRadius: Metric.groupRadius, style: .continuous)
        return VStack(alignment: .leading, spacing: 0) { rows() }
            .padding(.horizontal, 14)
            .background(palette.surface.color, in: group)
            .overlay { group.strokeBorder(palette.border.color.opacity(0.75), lineWidth: Metric.hairline) }
    }

    private func title(for step: AppModel.SetupStep) -> String {
        switch step {
        case .journal: "Welcome to fatfish"
        case .permissions: "Grant macOS permissions"
        case .sources: "Choose what to capture"
        }
    }

    private func subtitle(for step: AppModel.SetupStep) -> String {
        switch step {
        case .journal: "Create your local encrypted journal on this Mac."
        case .permissions: "Optional—needed for window capture and /onboard. Open Settings, then drag the fatfish icon into the list."
        case .sources: "Every source starts off. Turn on only what you want fatfish to keep."
        }
    }
}
