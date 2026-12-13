import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// What fatfish may read, what macOS lets it read, and how to make it forget. Every switch is the
/// person's own yes or no; nothing here turns itself on.
struct SettingsSheetView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @FocusState private var tabsFocused: Bool
    @State private var showKeyboardFocusRing = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                tabBar
                Spacer(minLength: 8)
                IconButton(title: "Close", symbol: "xmark", shortcut: "Esc") { model.sheet = nil }
                    .keyboardShortcut(.cancelAction)
            }

            if isSnapshot {
                activeTabContent
                    .padding(.top, 16)
                    .frame(maxHeight: .infinity, alignment: .top)
                    .clipped()
            } else {
                ScrollView {
                    activeTabContent
                        .padding(.bottom, 4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .scrollIndicators(.automatic)
                .padding(.top, 16)
            }

            if let notice = model.notice {
                Text(notice).font(.control).foregroundStyle(palette.ink2.color).padding(.top, 10)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 16)
        .frame(width: Metric.sheet.width, height: Metric.sheet.height, alignment: .top)
        .background {
            // The live sheet gets its Liquid Glass material from presentationBackground in
            // TimelineWindowView; drawing it here too would double-stack the veil.
            if isSnapshot { WindowBackdrop(surface: .sheet).ignoresSafeArea() }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Settings")
        .onAppear {
            model.clearNotice()
            tabsFocused = true
            showKeyboardFocusRing = false
            if model.settingsTab == .sources {
                Task { await model.refreshCollectionConfig() }
            }
        }
        .onChange(of: model.settingsTab) { _, tab in
            model.clearNotice()
            if tab == .sources {
                Task { await model.refreshCollectionConfig() }
            }
        }
        .onDisappear {
            model.cancelForget()
            model.clearNotice()
        }
        .pollPermissions(active: model.settingsTab == .permissions)
    }

    private var visibleTabs: [AppModel.SettingsTab] {
        model.isNotInitialized ? [.shortcuts, .permissions, .updates] : AppModel.SettingsTab.allCases
    }

    /// Icon and name per section inside a strokeless tonal pill: the selected tab gets a concentric
    /// selection capsule, never a nested stroke. ⌘1–⌘5 jump; ← → step while the bar has focus.
    private var tabBar: some View {
        @Bindable var model = model
        let palette = AppPalette.of(scheme, contrast: contrast)
        let tabs = visibleTabs
        return HStack(spacing: 2) {
            ForEach(Array(tabs.enumerated()), id: \.element) { index, tab in
                SettingsTabButton(tab: tab, index: index, meaning: dotMeaning(tab))
            }
        }
        .padding(3)
        .background(palette.surface.color, in: .capsule)
        .focusable()
        .focused($tabsFocused)
        .focusEffectDisabled()
        .onKeyPress(.leftArrow) {
            showKeyboardFocusRing = true
            stepTab(-1)
            return .handled
        }
        .onKeyPress(.rightArrow) {
            showKeyboardFocusRing = true
            stepTab(1)
            return .handled
        }
        .overlay {
            // Keyboard focus ring appears when navigating the bar with arrow keys, never on mouse open.
            if tabsFocused && showKeyboardFocusRing {
                Capsule()
                    .strokeBorder(palette.ink2.color, lineWidth: 1.5)
                    .allowsHitTesting(false)
            }
        }
        .accessibilityRepresentation {
            Picker("Settings section", selection: $model.settingsTab) {
                ForEach(tabs) { tab in
                    let meaning = dotMeaning(tab)
                    Text(meaning.isEmpty ? tab.rawValue : "\(tab.rawValue), \(meaning.lowercased())").tag(tab)
                }
            }
            .pickerStyle(.segmented)
        }
    }

    /// What a tab's dot says, in words.
    private func dotMeaning(_ tab: AppModel.SettingsTab) -> String {
        if tab == .updates, model.updateState.availableUpdate != nil { return "Update available" }
        if tab == .permissions, model.needsPermissionAttention { return "Needs your attention" }
        if tab == .shortcuts, model.needsShortcutAttention { return "Shortcut conflict" }
        return ""
    }

    private func stepTab(_ delta: Int) {
        let tabs = visibleTabs
        guard let index = tabs.firstIndex(of: model.settingsTab) else {
            if let first = tabs.first { model.settingsTab = first }
            return
        }
        model.settingsTab = tabs[min(max(index + delta, 0), tabs.count - 1)]
    }

    @ViewBuilder private var activeTabContent: some View {
        switch model.settingsTab {
        case .sources:
            SourcesGroup()
        case .shortcuts:
            GroupedCard(spacing: 4) { ShortcutsGroup() }
        case .permissions:
            PermissionsGroup()
        case .updates:
            GroupedCard(spacing: 4) { UpdatesGroup() }
        case .data:
            GroupedCard { ForgetRow() }
        }
    }
}

/// One section in the tab bar. Hover is instant: the bar is touched often.
private struct SettingsTabButton: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false
    let tab: AppModel.SettingsTab
    let index: Int
    /// The dot's meaning, or empty when there is no dot.
    let meaning: String

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let selected = model.settingsTab == tab
        let fill: Color = selected ? palette.selection.color : hovered ? palette.hoverFill : .clear
        let shortcut = "\(tab.rawValue) (⌘\(index + 1))"
        Button {
            model.settingsTab = tab
        } label: {
            Label {
                Text(tab.rawValue)
            } icon: {
                Image(systemName: tab.symbol)
                    .overlay(alignment: .topTrailing) {
                        if let dot = dotColor(palette) { StatusDot(color: dot).offset(x: 3, y: -2) }
                    }
            }
            .labelStyle(.titleAndIcon)
            .font(.compactControl)
            .lineLimit(1)
            .foregroundStyle(selected ? palette.ink.color : palette.ink2.color)
            .padding(.horizontal, 9)
            .frame(height: Metric.compactControlHeight + 2)
            .background(fill, in: .capsule)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .keyboardShortcut(KeyEquivalent(Character("\(index + 1)")), modifiers: .command)
        .help(meaning.isEmpty ? shortcut : "\(shortcut) · \(meaning)")
        .accessibilityValue(meaning)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func dotColor(_ palette: AppPalette) -> RGB? {
        if tab == .updates, model.updateState.availableUpdate != nil { return palette.live }
        if tab == .permissions, model.needsPermissionAttention { return palette.attention }
        if tab == .shortcuts, model.needsShortcutAttention { return palette.attention }
        return nil
    }
}

private extension AppModel.SettingsTab {
    var symbol: String {
        switch self {
        case .sources: "square.stack.3d.up"
        case .shortcuts: "command"
        case .permissions: "lock.shield"
        case .updates: "arrow.down.circle"
        case .data: "externaldrive"
        }
    }
}

/// A group of rows: one tonal step up from the ground, parted by space and subtle hover fills
/// rather than horizontal hairlines.
struct GroupedCard<Rows: View>: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    var spacing: CGFloat = 2
    @ViewBuilder let rows: Rows

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: spacing) { rows }
            .padding(5)
            .background(palette.surface.color, in: .rect(cornerRadius: Metric.groupRadius, style: .continuous))
    }
}

/// Every capture source row, grouped by workspace sources and coding agents with no divider lines.
struct SourcesGroup: View {
    private static let workspaceFeeders: [Feeder] = [.git, .note, .window, .shell]

    @Environment(AppModel.self) private var model

    private var agentFeeders: [Feeder] {
        Feeder.allCases.filter { !Self.workspaceFeeders.contains($0) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            GroupedCard(spacing: 2) {
                ForEach(Self.workspaceFeeders, id: \.self) { feeder in
                    if feeder == .git {
                        VStack(alignment: .leading, spacing: 4) {
                            SourceRow(source: model.source(feeder))
                            GitBackfillRow(source: model.source(.git))
                        }
                        .padding(.bottom, 4)
                    } else if feeder == .note {
                        VStack(alignment: .leading, spacing: 4) {
                            SourceRow(source: model.source(feeder))
                            NoteVoiceDictationRow()
                            WatchedFoldersRow(source: model.source(.note))
                        }
                        .padding(.bottom, 4)
                    } else if feeder == .window {
                        VStack(alignment: .leading, spacing: 4) {
                            SourceRow(source: model.source(feeder))
                            WindowPicturesRow(source: model.source(.window))
                            WindowAutoCaptureRow(source: model.source(.window))
                        }
                        .padding(.bottom, 4)
                    } else {
                        SourceRow(source: model.source(feeder))
                    }
                }
            }
            if !agentFeeders.isEmpty {
                SectionLabel(text: "Agents", inset: 14)
                    .padding(.top, 10)
                    .padding(.bottom, 5)
                GroupedCard(spacing: 2) {
                    ForEach(agentFeeders, id: \.self) { feeder in
                        SourceRow(source: model.source(feeder))
                    }
                    DisclosureGroup("Additional agents") {
                        if !model.source(.transcript).isOn {
                            Text("These agents share the Claude Code source. Turning it on also collects Claude Code history.")
                                .font(.quiet)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        ForEach(ExtraAgentAdapter.allCases) { adapter in
                            ExtraAgentAdapterRow(adapter: adapter)
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 6)
                }
                SectionLabel(text: "Agent access", inset: 14)
                    .padding(.top, 10)
                    .padding(.bottom, 5)
                GroupedCard(spacing: 2) {
                    MCPAgentSetupRow()
                }
            }
            if !model.onboardHotkeyRegistered {
                GroupedCard {
                    SettingRow(
                        name: "Explain a task shortcut",
                        detail: "\(model.onboardShortcut.displayLabel) is already used by another app.",
                        symbol: "exclamationmark.triangle"
                    ) {
                        EmptyView()
                    }
                }
                .padding(.top, 10)
            }
        }
    }
}

/// Manages local-only key capture while a person explicitly clicks a shortcut recorder pill in
/// Settings. Never installs a global monitor and cleans up deterministically on exit.
@MainActor
@Observable
private final class ShortcutRecorderSession {
    private(set) var recording: GlobalHotkey.Shortcut?
    private(set) var feedback: (shortcut: GlobalHotkey.Shortcut, message: String)?
    @ObservationIgnored private var monitor: Any?
    @ObservationIgnored private var chordDetector = BothOptionsChordDetector()
    @ObservationIgnored private weak var activeModel: AppModel?

    isolated deinit {
        stop()
    }

    func toggle(_ shortcut: GlobalHotkey.Shortcut, model: AppModel) {
        if recording == shortcut {
            stop()
            return
        }
        start(shortcut, model: model)
    }

    func start(_ shortcut: GlobalHotkey.Shortcut, model: AppModel) {
        stop()
        activeModel = model
        recording = shortcut
        feedback = nil
        chordDetector.reset()
        model.setShortcutRecording(true)
        // Local-only monitor active strictly while recording inside Settings.
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .flagsChanged]) { [weak self] event in
            let type = event.type
            let rawFlags = event.modifierFlags.rawValue
            let modifiers = ShortcutModifiers(nsModifierFlags: event.modifierFlags)
            let keyCode = type == .keyDown ? UInt32(event.keyCode) : 0
            let consume = MainActor.assumeIsolated {
                self?.handleEvent(type: type, rawFlags: rawFlags, keyCode: keyCode, modifiers: modifiers) ?? false
            }
            return consume ? nil : event
        }
    }

    func stop() {
        if let monitor {
            NSEvent.removeMonitor(monitor)
            self.monitor = nil
        }
        let model = activeModel
        activeModel = nil
        let wasRecording = recording != nil
        recording = nil
        chordDetector.reset()
        if wasRecording {
            model?.setShortcutRecording(false)
        }
    }

    func clearFeedback() {
        feedback = nil
    }

    /// Returns `true` to consume the event (suppressing sheet cancel / menu shortcuts while recording).
    private func handleEvent(
        type: NSEvent.EventType,
        rawFlags: UInt,
        keyCode: UInt32,
        modifiers: ShortcutModifiers
    ) -> Bool {
        guard let target = recording, let model = activeModel else { return false }
        switch type {
        case .flagsChanged:
            if chordDetector.process(rawFlags: rawFlags) {
                commit(.bothOptions, for: target, model: model)
            }
            return false
        case .keyDown:
            if keyCode == ShortcutBinding.keyCodeEscape && modifiers.isEmpty {
                stop()
                return true
            }
            if let binding = ShortcutBinding.validatedKeyCombo(keyCode: keyCode, modifiers: modifiers) {
                commit(binding, for: target, model: model)
            } else {
                feedback = (target, "Include ⌘, ⌥, or ⌃ — or press Left ⌥ + Right ⌥.")
            }
            return true
        default:
            return false
        }
    }

    private func commit(_ binding: ShortcutBinding, for target: GlobalHotkey.Shortcut, model: AppModel) {
        stop()
        if let error = model.updateShortcut(binding, for: target) {
            feedback = (target, error)
        } else {
            feedback = nil
        }
    }
}

/// Global shortcut customization for Capture front window and Explain a task.
struct ShortcutsGroup: View {
    @Environment(AppModel.self) private var model
    @State private var recorder = ShortcutRecorderSession()

    var body: some View {
        ShortcutRow(
            shortcut: .capture,
            name: "Capture front window",
            subtitle: "From anywhere on your Mac",
            symbol: "viewfinder",
            help: "Captures the front window from anywhere on your Mac",
            recorder: recorder
        )
        ShortcutRow(
            shortcut: .onboard,
            name: "Explain a task",
            subtitle: "Walk through a task with /onboard",
            symbol: "text.bubble",
            help: "Opens /onboard to walk through a task",
            recorder: recorder
        )
        .onDisappear {
            recorder.stop()
            recorder.clearFeedback()
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didResignActiveNotification)) { _ in
            recorder.stop()
        }
    }
}

private struct ShortcutRow: View {
    @Environment(AppModel.self) private var model
    let shortcut: GlobalHotkey.Shortcut
    let name: String
    let subtitle: String
    let symbol: String
    let help: String
    let recorder: ShortcutRecorderSession

    var body: some View {
        let binding = model.shortcut(for: shortcut)
        let isRecording = recorder.recording == shortcut
        let isDefault = binding == shortcut.defaultBinding
        let detail: String = {
            if isRecording {
                return "Press a shortcut, or Left ⌥ + Right ⌥. Esc cancels."
            }
            if let feedback = recorder.feedback, feedback.shortcut == shortcut {
                return feedback.message
            }
            if !model.isHotkeyRegistered(for: shortcut) {
                return "\(binding.displayLabel) is already used by another app."
            }
            return subtitle
        }()

        SettingRow(name: name, detail: detail, symbol: symbol, help: help) {
            if !isDefault && !isRecording {
                Button("Reset") {
                    recorder.clearFeedback()
                    model.resetShortcut(for: shortcut)
                }
                .buttonStyle(PillButtonStyle(compact: true))
                .help("Reset to \(shortcut.defaultBinding.displayLabel)")
            }
            ShortcutRecorderPill(
                label: isRecording ? "Press shortcut…" : binding.displayLabel,
                accessibilityLabel: isRecording
                    ? "Recording \(name) shortcut. Press a shortcut or Escape to cancel."
                    : "\(name) shortcut, \(binding.accessibilityLabel). Click to change.",
                isRecording: isRecording
            ) {
                recorder.toggle(shortcut, model: model)
            }
        }
    }
}

private struct ShortcutRecorderPill: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var hovered = false
    let label: String
    let accessibilityLabel: String
    let isRecording: Bool
    let action: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let fill: Color = isRecording ? palette.selection.color : hovered ? palette.hoverFill : palette.quietFill
        Button(action: action) {
            Text(label)
                .font(.compactControl)
                .foregroundStyle(palette.ink.color)
                .lineLimit(1)
                .padding(.horizontal, 10)
                .frame(height: Metric.compactControlHeight)
                .background(fill, in: .capsule)
                .overlay {
                    if isRecording && !isSnapshot {
                        Capsule()
                            .strokeBorder(palette.ink2.color, lineWidth: 1.5)
                            .allowsHitTesting(false)
                    }
                }
                .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .accessibilityLabel(accessibilityLabel)
        .help(isRecording ? "Press shortcut or Esc to cancel" : "Click to customize shortcut")
    }
}

/// The three macOS permissions fatfish can use.
struct PermissionsGroup: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            GroupedCard(spacing: 4) {
                PermissionRow(
                    name: "Accessibility", detail: "Window text", symbol: "accessibility",
                    allowed: model.permissions.accessibility, permission: .accessibility)
                PermissionRow(
                    name: "Screen Recording", detail: "Window pictures, /onboard", symbol: "display",
                    allowed: model.permissions.screenRecording, permission: .screenRecording)
                PermissionRow(
                    name: "Microphone", detail: "Dictation in /onboard, New Note", symbol: "mic",
                    allowed: model.permissions.microphone, permission: .microphone)
            }
            if !model.isSynthetic && !model.permissions.allCaptureAllowed,
                let duplicate = model.duplicateAppBundles.first
            {
                HStack(alignment: .center, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle")
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text("Another copy exists at \(PermissionProbe.displayPath(for: duplicate)). Remove it so System Settings grants permission to this copy.")
                        .font(.quiet)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button("Show") { model.revealBundleInFinder(duplicate) }
                        .buttonStyle(PillButtonStyle(compact: true))
                        .help("Show the duplicate fatfish.app in Finder")
                }
                .foregroundStyle(AppPalette.of(scheme, contrast: contrast).ink2.color)
                .padding(.horizontal, 10)
            }
            if !model.isSynthetic && !model.permissions.allCaptureAllowed {
                HStack(alignment: .center, spacing: 8) {
                    Image(systemName: "info.circle")
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text(recoveryMessage)
                        .font(.quiet)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    if !model.permissions.screenRecording {
                        Button("Quit & Reopen") { model.relaunchApp() }
                            .buttonStyle(PillButtonStyle(compact: true))
                            .help("Relaunch fatfish so macOS applies Screen Recording access")
                    }
                    Button("Reset") {
                        Task { await model.resetMissingCapturePermissions() }
                    }
                    .buttonStyle(PillButtonStyle(compact: true))
                    .help("Clear stale macOS permission entries from earlier updates and open System Settings")
                }
                .foregroundStyle(AppPalette.of(scheme, contrast: contrast).ink3.color)
                .padding(.horizontal, 10)
            }
            if !model.isSynthetic {
                Text(signingSummaryText)
                    .font(.quiet)
                    .foregroundStyle(AppPalette.of(scheme, contrast: contrast).ink3.color)
                    .padding(.horizontal, 10)
            }
        }
    }

    private var recoveryMessage: String {
        if !model.permissions.accessibility && !model.permissions.screenRecording {
            return "Already on in System Settings? Reset stale entries from an older update, or remove with − and re-add."
        }
        if !model.permissions.screenRecording {
            return "Already on in System Settings? macOS needs Quit & Reopen (or Reset if granted to an older update)."
        }
        return "Already on in System Settings? Reset the stale entry, or select fatfish, click −, and drag it back in."
    }

    private var signingSummaryText: String {
        switch PermissionProbe.codeSigningStatus {
        case .certificate(let authority):
            return "Signed with \(authority) · permissions stay intact across updates."
        case .adHoc:
            return "Ad-hoc build · macOS resets permissions on updates unless signed with a local \"fatfish\" certificate."
        }
    }
}

private struct PermissionPollingModifier: ViewModifier {
    @Environment(AppModel.self) private var model
    @Environment(\.isSnapshot) private var isSnapshot
    let active: Bool
    let interval: Duration

    func body(content: Content) -> some View {
        content.task(id: active) {
            // While visible beside System Settings, poll read-only so granting permission in
            // System Settings flips the UI to Allowed in real time.
            guard active, !isSnapshot, !model.isSynthetic else { return }
            while !Task.isCancelled {
                model.refreshPermissionsOnly()
                try? await Task.sleep(for: model.permissions.allAllowed ? .seconds(5) : interval)
            }
        }
    }
}

extension View {
    func pollPermissions(active: Bool = true, interval: Duration = .seconds(1)) -> some View {
        modifier(PermissionPollingModifier(active: active, interval: interval))
    }
}


/// How far a setting that belongs to the one above it is set in: aligned with the parent's label.
let subIndent: CGFloat = Metric.settingIconWidth + 10

/// A row of settings: a quiet leading icon (an SF Symbol or a first-class source/app glyph), its
/// name, a smaller muted detail line only when helpful, and its control at the trailing edge,
/// which never truncates.
struct SettingRow<Control: View>: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false
    let name: String
    var detail: String? = nil
    var detailFont: Font = .quiet
    var symbol: String? = nil
    var glyph: SupportedAppGlyph? = nil
    var help: String? = nil
    var indent: CGFloat = 0
    var compact = false
    @ViewBuilder let control: () -> Control

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let row = HStack(spacing: 10) {
            if let glyph {
                AppGlyphView(glyph: glyph, side: compact ? 13 : 16)
                    .foregroundStyle(hovered ? palette.icon.color : palette.ink3.color)
                    .frame(width: Metric.settingIconWidth, alignment: .center)
                    .accessibilityHidden(true)
            } else if let symbol {
                Image(systemName: symbol)
                    .font(compact ? .compactControl : .rowIcon)
                    .foregroundStyle(hovered ? palette.icon.color : palette.ink3.color)
                    .frame(width: Metric.settingIconWidth, alignment: .center)
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(name)
                    .font(compact ? .compactControl : .controlStrong)
                    .foregroundStyle(compact ? palette.ink2.color : palette.ink.color)
                    .lineLimit(1)
                if let detail {
                    Text(detail)
                        .font(detailFont)
                        .foregroundStyle(palette.ink3.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 12)
            HStack(spacing: 8) { control() }.fixedSize()
        }
        .padding(.leading, 9 + indent)
        .padding(.trailing, 9)
        .padding(.vertical, compact ? 3 : (detail == nil ? 4 : 7))
        .frame(minHeight: compact ? 28 : (detail == nil ? Metric.settingRowHeight : 46))
        .background(hovered ? palette.hoverFill : .clear, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .contentShape(.rect)
        .onHover { hovered = $0 }
        if let help { row.help(help) } else { row }
    }
}

struct SourceRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let source: SourceStatus

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let hotkeyWarning = source.feeder == .window && !model.captureHotkeyRegistered
            ? "Shortcut \(model.captureShortcut.displayLabel) is already used by another app."
            : nil
        let help = source.feeder == .window
            ? "The text of the front window, when you press \(model.captureShortcut.displayLabel)"
            : source.feeder.summary
        let showGitHookPrompt = source.feeder == .git && source.isOn && !model.isGlobalGitHookInstalled
        SettingRow(
            name: source.feeder.label,
            detail: hotkeyWarning,
            glyph: SupportedApps.glyph(for: source.feeder),
            help: help
        ) {
            if showGitHookPrompt {
                Text("Hook off").font(.quiet).foregroundStyle(palette.ink3.color)
                Button(model.isInstallingGitHook ? "Installing…" : "Install hook") {
                    Task { await model.installGitGlobalHook() }
                }
                .buttonStyle(PillButtonStyle(compact: true))
                .disabled(model.isInstallingGitHook)
                .help("Install git's global post-commit hook so commits sync automatically")
            } else {
                Text(state).font(.quiet).foregroundStyle(palette.ink3.color).monospacedDigit()
            }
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

/// One-click local folder scan to backfill the last 30 days of git commits.
struct GitBackfillRow: View {
    @Environment(AppModel.self) private var model
    let source: SourceStatus

    var body: some View {
        SettingRow(
            name: "Backfill local repos",
            detail: model.isScanningGitRepos
                ? "Scanning folders for git repositories…"
                : "Import the last 30 days of commits from a code folder.",
            symbol: "clock.arrow.circlepath",
            help: "Choose a folder of local git repositories to import the last 30 days of commits",
            indent: subIndent,
            compact: true
        ) {
            Button(model.isScanningGitRepos ? "Scanning…" : "Scan folder…") {
                Task { await model.pickAndScanGitFolder() }
            }
            .buttonStyle(PillButtonStyle(compact: true))
            .disabled(!source.isOn || model.isScanningGitRepos)
        }
        .disabled(!source.isOn)
        .opacity(source.isOn ? 1 : 0.5)
    }
}

/// Zero-network local MCP setup copy controls for coding agents.
struct MCPAgentSetupRow: View {
    @Environment(AppModel.self) private var model
    @State private var copiedKind: String?
    @State private var resetTask: Task<Void, Never>?

    var body: some View {
        SettingRow(
            name: "Local MCP server",
            detail: "Zero-network memory for Claude Code, Cursor, Codex, and Zed.",
            symbol: "cable.connector",
            help: "Copy local stdio MCP configuration for coding agents"
        ) {
            Button(copiedKind == "json" ? "Copied" : "Copy JSON") {
                model.copyMCPConfigJSON()
                flash("json")
            }
            .buttonStyle(PillButtonStyle(compact: true))
            .help("Copy mcpServers JSON config matching fatfish mcp --print-config")
            Button(copiedKind == "claude" ? "Copied" : "Claude CLI") {
                model.copyMCPClaudeCommand()
                flash("claude")
            }
            .buttonStyle(PillButtonStyle(compact: true))
            .help("Copy `claude mcp add fatfish -- fatfish mcp`")
        }
        .onDisappear { resetTask?.cancel() }
    }

    private func flash(_ kind: String) {
        copiedKind = kind
        resetTask?.cancel()
        resetTask = Task {
            try? await Task.sleep(for: .milliseconds(1600))
            if !Task.isCancelled, copiedKind == kind {
                copiedKind = nil
            }
        }
    }
}

/// Off-by-default on-device dictation toggle for New Note. Toggling this never requests
/// microphone or speech recognition permissions; macOS asks only when the person explicitly
/// clicks the microphone button inside New Note.
struct NoteVoiceDictationRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        SettingRow(
            name: "Voice dictation in New Note",
            detail: "Turn speech into words on this Mac. Audio is never saved.",
            symbol: "mic",
            help: "Show a microphone button in New Note for on-device dictation",
            indent: subIndent,
            compact: true
        ) {
            Toggle("Voice dictation in New Note", isOn: $model.voiceNotesEnabled)
                .toggleStyle(SwitchToggleStyle())
        }
    }
}

/// Pixels are their own consent, apart from a window's text.
struct WindowPicturesRow: View {
    @Environment(AppModel.self) private var model
    let source: SourceStatus

    var body: some View {
        SettingRow(
            name: "Pictures", symbol: "photo",
            help: "Keep a picture beside a window's text", indent: subIndent, compact: true
        ) {
            Toggle("Window pictures", isOn: Binding(get: { source.imagesEnabled }, set: { on in Task { await model.setWindowImages(on) } }))
                .toggleStyle(SwitchToggleStyle())
        }
        .disabled(!source.isOn)
        .opacity(source.isOn ? 1 : 0.5)
    }
}

/// Opt-in calm automatic capture when switching apps or pausing on a window.
struct WindowAutoCaptureRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let source: SourceStatus

    var body: some View {
        @Bindable var model = model
        let palette = AppPalette.of(scheme, contrast: contrast)
        let paused = source.isOn && model.autoCaptureEnabled && model.isAutoCapturePaused
        let detail: String = {
            if paused, let mins = model.autoCapturePauseRemainingMinutes {
                return "Paused for \(mins) more minute\(mins == 1 ? "" : "s")."
            }
            return "Quietly capture on app switches and pauses; skips passwords and idle."
        }()
        VStack(alignment: .leading, spacing: 2) {
            SettingRow(
                name: "Auto-capture active windows",
                detail: detail,
                symbol: "sparkles.rectangle.stack",
                help: "Automatically capture non-excluded active windows without showing a popup",
                indent: subIndent,
                compact: true
            ) {
                if source.isOn && model.autoCaptureEnabled {
                    Button(paused ? "Resume" : "Pause 30m") {
                        if paused {
                            model.resumeAutoCapture()
                        } else {
                            model.pauseAutoCapture(minutes: 30)
                        }
                    }
                    .buttonStyle(PillButtonStyle(compact: true))
                    .help(paused ? "Resume passive window auto-capture" : "Pause passive window auto-capture for 30 minutes")
                }
                Toggle("Auto-capture active windows", isOn: $model.autoCaptureEnabled)
                    .toggleStyle(SwitchToggleStyle())
            }
            ForEach(model.autoCaptureExcludedApps, id: \.self) { appName in
                HStack(spacing: 8) {
                    Text("Excluded: \(appName)")
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    Button {
                        model.removeAutoCaptureExclusion(appName)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.metaIcon)
                            .foregroundStyle(palette.ink3.color)
                    }
                    .buttonStyle(.plain)
                    .help("Allow \(appName) in auto-capture again")
                    .accessibilityLabel("Allow \(appName) in auto-capture")
                }
                .padding(.leading, 9 + subIndent + Metric.settingIconWidth + 10)
                .padding(.trailing, 12)
                .padding(.vertical, 3)
            }
        }
        .disabled(!source.isOn)
        .opacity(source.isOn ? 1 : 0.5)
    }
}

/// Watched local Markdown / Obsidian folders synced into Notes on explicit opt-in.
struct WatchedFoldersRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let source: SourceStatus
    @State private var found: [ObsidianVaultSuggestion]?

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 2) {
            SettingRow(
                name: "Watched folders",
                detail: model.watchedFolders.isEmpty
                    ? "Sync Obsidian vaults or local Markdown docs as notes."
                    : "\(model.watchedFolders.count) local folder\(model.watchedFolders.count == 1 ? "" : "s") synced",
                symbol: "folder",
                help: "Choose local Markdown folders to keep synced into your notes",
                indent: subIndent,
                compact: true
            ) {
                Button("Add folder…") {
                    Task { await model.pickAndWatchMarkdownFolder() }
                }
                .buttonStyle(PillButtonStyle(compact: true))
                .disabled(!source.isOn || model.isUpdatingCollectionConfig)
            }
            ForEach(model.watchedFolders, id: \.self) { folder in
                HStack(spacing: 8) {
                    Text(PermissionProbe.displayPath(for: URL(fileURLWithPath: folder)))
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer(minLength: 8)
                    Button {
                        Task { await model.unwatchMarkdownFolder(folder) }
                    } label: {
                        Image(systemName: "xmark")
                            .font(.metaIcon)
                            .foregroundStyle(palette.ink3.color)
                    }
                    .buttonStyle(.plain)
                    .help("Stop watching folder")
                    .accessibilityLabel("Stop watching \(folder)")
                    .disabled(model.isUpdatingCollectionConfig)
                }
                .padding(.leading, 9 + subIndent + Metric.settingIconWidth + 10)
                .padding(.trailing, 12)
                .padding(.vertical, 3)
            }
            if source.isOn {
                if !model.isSynthetic {
                    Button("Find Markdown folders in Documents…") {
                        let home = FileManager.default.homeDirectoryForCurrentUser
                        Task {
                            found = await Task.detached(priority: .utility) {
                                ObsidianVaultDiscovery.markdownFolders(home: home)
                            }.value
                        }
                    }
                    .buttonStyle(.plain)
                    .font(.quiet)
                    .padding(.leading, 9 + subIndent + Metric.settingIconWidth + 10)
                    if found?.isEmpty == true {
                        Text("No matching folders found. Use Add folder to choose one.")
                            .font(.quiet)
                            .padding(.leading, 9 + subIndent + Metric.settingIconWidth + 10)
                    }
                }
                let additional = ObsidianVaultDiscovery.unwatchedSuggestions(
                    from: found ?? [],
                    watchedFolders: model.watchedFolders + model.suggestedObsidianVaults.map(\.path)
                )
                ForEach(model.suggestedObsidianVaults + additional) { vault in
                    HStack(spacing: 8) {
                        Text(PermissionProbe.displayPath(for: URL(fileURLWithPath: vault.path)))
                            .font(.quiet)
                            .foregroundStyle(palette.ink3.color)
                            .lineLimit(1)
                        Spacer(minLength: 8)
                        Button("Watch") {
                            Task { await model.watchMarkdownFolder(vault.path) }
                        }
                        .buttonStyle(PillButtonStyle(compact: true))
                        .disabled(model.isUpdatingCollectionConfig)
                        .help("Start syncing \(vault.name) into Notes")
                    }
                    .padding(.leading, 9 + subIndent + Metric.settingIconWidth + 10)
                    .padding(.trailing, 12)
                    .padding(.vertical, 3)
                }
            }
        }
        .disabled(!source.isOn)
        .opacity(source.isOn ? 1 : 0.5)
    }
}

/// Opt-in extra coding-agent adapters routed through local sync.
struct ExtraAgentAdapterRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let adapter: ExtraAgentAdapter

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let isOn = model.enabledAdapters.contains(adapter)
        SettingRow(
            name: adapter.label,
            glyph: adapter.glyph,
            help: adapter.summary
        ) {
            if isOn {
                Text(model.source(.transcript).isOn ? "On" : "Inactive")
                    .font(.quiet).foregroundStyle(palette.ink3.color)
            }
            Toggle(adapter.label, isOn: Binding(
                get: { isOn },
                set: { on in Task { await model.setAgentAdapter(adapter, on: on) } }
            ))
            .toggleStyle(SwitchToggleStyle())
            .disabled(model.isUpdatingCollectionConfig || (!isOn && !model.source(.transcript).isOn))
        }
    }
}

struct PermissionRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let name: String
    let detail: String
    let symbol: String
    let allowed: Bool
    let permission: PermissionProbe.Permission

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        SettingRow(name: name, detail: detail, symbol: symbol) {
            if allowed {
                HStack(spacing: 6) {
                    StatusDot(color: palette.live)
                    Text("Allowed").font(.quiet).foregroundStyle(palette.ink3.color)
                }
            } else if permission == .microphone, model.permissions.microphoneAccess == .notDetermined {
                Button("Allow") { Task { await model.requestMicrophoneAccess() } }
                    .buttonStyle(PillButtonStyle())
            } else {
                HStack(spacing: 4) {
                    if permission.acceptsAppDrop { DraggableAppChip(permission: permission) }
                    IconButton(title: "Open System Settings", symbol: "arrow.up.forward.app") {
                        model.openSettings(for: permission)
                    }
                    if permission.acceptsAppDrop { PermissionFixMenu(permission: permission) }
                }
            }
        }
    }
}

/// The real `fatfish.app`, to drag into a macOS Privacy list that accepts `.app` drops
/// (Accessibility, Screen Recording). Dropping it hands System Settings the app's file URL.
struct DraggableAppChip: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var hovered = false
    let permission: PermissionProbe.Permission

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let appURL = model.isSynthetic ? nil : PermissionProbe.runningAppURL
        let icon = model.isSynthetic ? PermissionProbe.fallbackAppIcon : PermissionProbe.runningAppIcon

        HStack(spacing: 4) {
            Image(nsImage: icon)
                .resizable()
                .interpolation(.high)
                .frame(width: 18, height: 18)
                .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
            Image(systemName: "line.3.horizontal")
                .font(.badge)
                .foregroundStyle(palette.ink3.color)
        }
        .padding(.horizontal, 6)
        .frame(height: Metric.iconButton)
        .background(hovered ? palette.hoverFill : palette.quietFill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .overlay {
            if !isSnapshot, let appURL {
                DraggableAppBundleSurface(appURL: appURL, icon: icon) {
                    model.openSettings(for: permission)
                }
            }
        }
        .onHover { hovered = $0 }
        .help("Drag fatfish into the list in System Settings")
        .accessibilityLabel("Drag fatfish.app into System Settings")
    }
}

/// When a permission won't take: find the app, reset its grant, or relaunch so macOS sees it.
struct PermissionFixMenu: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    let permission: PermissionProbe.Permission

    var body: some View {
        // ImageRenderer cannot draw an AppKit menu, so a plate shows its glyph.
        if isSnapshot {
            Image(systemName: "ellipsis")
                .font(.control)
                .foregroundStyle(AppPalette.of(scheme, contrast: contrast).icon.color)
                .frame(width: Metric.iconButton, height: Metric.iconButton)
                .accessibilityHidden(true)
        } else {
            Menu {
                Button("Show in Finder") { model.revealAppInFinder() }
                switch permission {
                case .accessibility:
                    Button("Ask macOS to Add fatfish") { model.requestAccessibilityAccess() }
                    Button("Quit & Reopen") { model.relaunchApp() }
                    Button("Reset Accessibility") { Task { await model.resetAccessibilityPermission() } }
                case .screenRecording:
                    Button("Quit & Reopen") { model.relaunchApp() }
                    Button("Reset Screen Recording") { Task { await model.resetScreenRecordingPermission() } }
                case .microphone:
                    EmptyView()
                }
            } label: {
                Image(systemName: "ellipsis")
            }
            .menuStyle(.button)
            .buttonStyle(IconButtonStyle())
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Troubleshoot")
            .accessibilityLabel("Troubleshoot \(permissionName)")
        }
    }

    private var permissionName: String {
        switch permission {
        case .accessibility: "Accessibility"
        case .screenRecording: "Screen Recording"
        case .microphone: "Microphone"
        }
    }
}

/// Opt-in release checks against GitHub Releases (off by default, so a fresh install makes no
/// network call), a manual check, and a one-click verified update.
struct UpdatesGroup: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        @Bindable var model = model
        SettingRow(name: title, detail: detail, symbol: statusSymbol) {
            updateControl
        }
        SettingRow(
            name: "Check daily", detail: "Checks GitHub Releases at launch and once a day",
            symbol: "clock"
        ) {
            Toggle("Check daily", isOn: $model.automaticUpdateChecksEnabled)
                .toggleStyle(SwitchToggleStyle())
        }
        if !model.isSynthetic, let duplicate = model.duplicateAppBundles.first {
            SettingRow(
                name: "Duplicate copy found",
                detail: "Remove \(PermissionProbe.displayPath(for: duplicate)) so updates and macOS permissions stay in sync.",
                symbol: "exclamationmark.triangle"
            ) {
                Button("Show") { model.revealBundleInFinder(duplicate) }
                    .buttonStyle(PillButtonStyle(compact: true))
                    .help("Show the duplicate fatfish.app in Finder")
            }
        }
    }

    private var statusSymbol: String {
        switch model.updateState {
        case .upToDate: "checkmark.circle"
        default: "arrow.down.circle"
        }
    }

    private var title: String {
        if let update = model.updateState.availableUpdate {
            return "\(update.version) available"
        }
        return "fatfish \(model.appVersionString)"
    }

    private var detail: String? {
        switch model.updateState {
        case .idle:
            "Installed version"
        case .checking:
            "Checking…"
        case .upToDate(let checkedAt):
            model.isSynthetic ? "Up to date" : "Up to date · \(model.clock.ago(checkedAt))"
        case .available:
            "Verified download from GitHub"
        case .installing(_, let stage):
            stage.label
        case .failed(let message, _):
            message
        }
    }

    @ViewBuilder private var updateControl: some View {
        switch model.updateState {
        case .idle, .upToDate, .failed(_, nil):
            IconButton(title: "Check for updates", symbol: "arrow.clockwise") {
                Task { await model.checkForUpdates(manual: true) }
            }
        case .checking, .installing:
            ProgressView().controlSize(.small)
        case .available(let update):
            IconButton(title: "Release notes", symbol: "doc.text") { model.openReleaseNotes(for: update) }
            Button("Update") { model.installAvailableUpdate() }
                .buttonStyle(PillButtonStyle(kind: .primary))
                .help("Install and relaunch")
        case .failed(_, let update?):
            IconButton(title: "Release notes", symbol: "doc.text") { model.openReleaseNotes(for: update) }
            Button("Retry") { model.installAvailableUpdate() }
                .buttonStyle(PillButtonStyle(kind: .primary))
                .help("Retry update installation")
        }
    }
}

/// Forgetting is for good, so it is shown first and asked twice.
private struct ForgetRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        switch model.forget {
        case .idle:
            SettingRow(name: "Forget everything", detail: "Everything on this Mac. Preview first.", symbol: "trash") {
                Button("Preview") { Task { await model.previewForget() } }.buttonStyle(PillButtonStyle())
            }
        case .previewed(let preview):
            SettingRow(name: Self.scopeSummary(preview) + " would be deleted", detail: span(preview)?.trimmingCharacters(in: .whitespaces), symbol: "trash") {
                Button("Cancel", action: model.cancelForget).buttonStyle(PillButtonStyle())
                Button("Forget…") { model.confirmForget() }
                    .id("forget-preview")
                    .buttonStyle(PillButtonStyle())
                    .disabled(!preview.hasAnythingToForget)
            }
        case .confirming(let preview):
            SettingRow(name: "Forget " + Self.scopeSummary(preview) + " for good?", detail: (span(preview) ?? "") + "Can't be undone.", symbol: "trash") {
                Button("Cancel", action: model.cancelForget).buttonStyle(PillButtonStyle())
                Button("Forget for good") { Task { await model.forgetEverything() } }
                    .id("forget-confirm")
                    .buttonStyle(PillButtonStyle(kind: .danger))
                    .disabled(!model.forgetConfirmArmed)
                    .help(model.forgetConfirmArmed ? "Deletes everything fatfish stored" : "Available in a moment")
            }
        case .done(let result):
            SettingRow(name: Self.doneSummary(result) + " forgotten", detail: "Earlier backups still hold them, encrypted.", symbol: "checkmark.circle") {
                Button("Done", action: model.cancelForget).buttonStyle(PillButtonStyle())
            }
        }
    }

    private static func count(_ items: Int) -> String { items == 1 ? "1 item" : "\(items) items" }

    private static func gapCount(_ gaps: Int) -> String { gaps == 1 ? "1 gap" : "\(gaps) gaps" }

    private static func scopeSummary(_ preview: ForgetPreview) -> String {
        countSummary(items: preview.items, gaps: preview.gaps)
    }

    private static func doneSummary(_ result: ForgetResult) -> String {
        countSummary(items: result.items, gaps: result.gaps)
    }

    private static func countSummary(items: Int, gaps: Int) -> String {
        switch (items, gaps) {
        case (0, let g) where g > 0: gapCount(g)
        case (let n, let g) where n > 0 && g > 0: "\(count(n)) and \(gapCount(g))"
        default: count(items)
        }
    }

    /// The days the preview spans, as a sentence ending in a space, or nil when it spans none.
    private func span(_ preview: ForgetPreview) -> String? {
        guard let first = preview.firstAt, let last = preview.lastAt else { return nil }
        let start = model.clock.day(first).lowercasedDay
        let end = model.clock.day(last).lowercasedDay
        return start == end ? "From \(start). " : "From \(start) to \(end). "
    }
}

extension String {
    /// "Today" inside a sentence is "today". "Dec 5" stays as it is.
    fileprivate var lowercasedDay: String { self == "Today" || self == "Yesterday" ? lowercased() : self }
}
