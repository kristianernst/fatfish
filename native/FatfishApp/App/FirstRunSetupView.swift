import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// First-time setup inside the fatfish window:
/// 1. Create the encrypted journal (on explicit user click — never silently at launch).
/// 2. Grant optional macOS permissions by dragging the `fatfish.app` icon straight into System Settings.
/// 3. Review the all-app choice. No data is read until the final button is pressed.
///
/// One column floating on the window's ground: no card, no edge.
struct FirstRunSetupView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var capture = true
    @AccessibilityFocusState private var titleFocused: Bool

    var body: some View {
        let step = model.activeSetupStep

        ZStack {
            WindowBackdrop(surface: .canvas).ignoresSafeArea()
            VStack(alignment: .leading, spacing: 0) {
                StepBars(count: 3, current: step.index)
                header(step: step)
                    .padding(.top, 14)
                Group {
                    switch step {
                    case .journal: journalStep
                    case .permissions: permissionsStep
                    case .sources: sourcesStep
                    }
                }
                .padding(.top, 20)
                if let notice = model.notice {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Image(systemName: "exclamationmark.circle").accessibilityHidden(true)
                        Text(notice).fixedSize(horizontal: false, vertical: true)
                    }
                    .font(.control)
                    .foregroundStyle(AppPalette.of(scheme, contrast: contrast).ink.color)
                    .padding(.top, 10)
                    .accessibilityElement(children: .combine)
                }
                Spacer(minLength: 16)
                footer(step: step)
            }
            .frame(maxWidth: Metric.setupWidth, maxHeight: 468, alignment: .top)
            .padding(.horizontal, 32)
            .padding(.vertical, 24)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .pollPermissions(active: step == .permissions)
        .onChange(of: model.activeSetupStep) { _, step in
            model.clearNotice()
            titleFocused = true
            AccessibilityNotification.Announcement("\(title(for: step)). Step \(step.index + 1) of 3").post()
        }
        .onChange(of: model.setupError) { _, error in
            if let error { AccessibilityNotification.Announcement(error).post() }
        }
    }

    private func header(step: SetupStep) -> some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let icon = model.isSynthetic ? PermissionProbe.fallbackAppIcon : PermissionProbe.runningAppIcon
        return HStack(spacing: 12) {
            Image(nsImage: icon)
                .resizable()
                .interpolation(.high)
                .frame(width: 36, height: 36)
                .clipShape(RoundedRectangle(cornerRadius: Metric.iconRadius(36), style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title(for: step))
                    .font(.sheetTitle)
                    .foregroundStyle(palette.ink.color)
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityFocused($titleFocused)
                Text(subtitle(for: step))
                    .font(.control)
                    .foregroundStyle(palette.ink3.color)
                    .lineLimit(1)
            }
        }
    }

    private var journalStep: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        return VStack(alignment: .leading, spacing: 10) {
            GroupedCard(spacing: 4) {
                SettingRow(
                    name: "Key", detail: "~/.config/fatfish/agents.key",
                    detailFont: .quietCode, symbol: "key",
                    help: "Owner-only (0600), excluded from Time Machine"
                ) { EmptyView() }
                SettingRow(
                    name: "Journal", detail: "~/.local/share/fatfish/agents/",
                    detailFont: .quietCode, symbol: "externaldrive",
                    help: "SQLCipher. Stays on this Mac."
                ) { EmptyView() }
            }
            if let error = model.setupError {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: "exclamationmark.circle").accessibilityHidden(true)
                    Text(error).fixedSize(horizontal: false, vertical: true)
                }
                .font(.control)
                .foregroundStyle(palette.ink.color)
                .padding(.top, 4)
                .accessibilityElement(children: .combine)
            }
        }
    }

    private var permissionsStep: some View {
        PermissionsGroup()
    }

    private var sourcesStep: some View {
        VStack(alignment: .leading, spacing: 12) {
            GroupedCard { CaptureSwitchRow(pending: $capture) }
            Text(capture
                ? "Your work stays on this Mac. Fatfish uses the permissions you grant and skips recognized private windows and password fields."
                : "You can turn capture on later in Settings.")
                .font(.control)
                .foregroundStyle(AppPalette.of(scheme, contrast: contrast).ink2.color)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 12)
        }
    }

    private func footer(step: SetupStep) -> some View {
        HStack(spacing: 10) {
            switch step {
            case .journal:
                Spacer(minLength: 0)
                Button(model.isInitializing ? "Creating…" : "Create journal") {
                    Task { await model.initializeJournal() }
                }
                .buttonStyle(PillButtonStyle(kind: .primary))
                .keyboardShortcut(.defaultAction)
                .disabled(model.isInitializing)
            case .permissions:
                Spacer(minLength: 0)
                Button("Continue") { model.setupStep = .sources }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
            case .sources:
                IconButton(title: "Back", symbol: "chevron.left", shortcut: "Esc") { model.setupStep = .permissions }
                    .keyboardShortcut(.cancelAction)
                Spacer(minLength: 0)
                Button(capture ? "Start capturing" : "Finish with capture off") {
                    Task { await model.finishSetup(capture: capture) }
                }
                .buttonStyle(PillButtonStyle(kind: .primary))
                .keyboardShortcut(.defaultAction)
            }
        }
        .disabled(model.isUpdatingCollectionConfig)
    }

    private func title(for step: SetupStep) -> String {
        switch step {
        case .journal: "Welcome to fatfish"
        case .permissions: "Permissions"
        case .sources: "Capture your work"
        }
    }

    private func subtitle(for step: SetupStep) -> String {
        switch step {
        case .journal: "An encrypted journal, only on this Mac."
        case .permissions: "Optional. Change anytime in Settings."
        case .sources: "One switch for all supported apps."
        }
    }
}
