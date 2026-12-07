import FatfishCore
import SwiftUI

/// The fatfish window: a calm timeline beside the moment being read, under the native toolbar and
/// its search field.
struct TimelineWindowView: View {
    @Environment(AppModel.self) private var model
    @FocusState private var searchFocused: Bool

    var body: some View {
        @Bindable var model = model
        content
            .frame(minWidth: 820, minHeight: 520)
            .toolbar { toolbar }
            .searchable(text: $model.query, placement: .toolbar, prompt: "Search")
            .searchFocused($searchFocused)
            .sheet(item: $model.sheet) { sheet in
                switch sheet {
                case .settings: SettingsSheetView()
                case .note: QuickNoteView()
                }
            }
            .onChange(of: model.searchRequests) { searchFocused = true }
            .task(id: [model.query, model.scope.rawValue]) {
                // Typing settles before fatfish is asked; status stays on its own refresh loop.
                if !model.query.isEmpty { try? await Task.sleep(for: .milliseconds(180)) }
                if !Task.isCancelled { await model.refreshTimeline() }
            }
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                // Back from System Settings, a permission may have changed.
                Task { await model.refreshStatus() }
            }
    }

    /// First-run setup or `/onboard` takes the timeline's place when active.
    private var content: some View {
        let showsSetup = model.showsFirstRunSetup
        let showsOnboard = !showsSetup && model.isShowingOnboard && model.onboard.isOpen
        return ZStack {
            if showsSetup {
                FirstRunSetupView().transition(.opacity)
            } else if showsOnboard {
                OnboardView().transition(.opacity)
            } else {
                TimelineContent(searchActive: searchFocused).transition(.opacity)
            }
        }
        .animation(Motion.reduced, value: showsSetup)
        .animation(Motion.reduced, value: showsOnboard)
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        // A healthy fish says nothing here either; first-run setup already explains itself in full.
        if !model.showsFirstRunSetup, case .attention(let sentence) = model.fishState {
            ToolbarItem(placement: .navigation) { AttentionLabel(sentence: sentence) }
        }
        if !model.showsFirstRunSetup, let update = model.updateState.availableUpdate {
            ToolbarItem(placement: .primaryAction) {
                Button("Update \(update.version.description)", systemImage: "arrow.down.circle") {
                    model.sheet = .settings
                }
                .help("fatfish \(update.version.description) is available — open Settings to install")
            }
        }
        ToolbarItem(placement: .primaryAction) {
            // With a task open, the same button, filled, goes back to the timeline and returns.
            if model.isShowingOnboard, model.onboard.isOpen {
                Button("Timeline", systemImage: "text.bubble.fill") { model.isShowingOnboard = false }.help("Back to the timeline")
            } else {
                Button("Explain a task", systemImage: "text.bubble") { Task { await model.explainTask() } }
                    .help("Explain a task (⌃⌥⌘O)")
                    .disabled(model.isNotInitialized)
            }
        }
        ToolbarItem(placement: .primaryAction) {
            Button("New note", systemImage: "square.and.pencil") { model.sheet = .note }
                .help("New note (⌘N)")
                .disabled(model.isNotInitialized)
        }
        ToolbarItem(placement: .primaryAction) {
            Button("Settings", systemImage: "gearshape") { model.sheet = .settings }
                .help("Settings (⌘,)")
                .disabled(model.isNotInitialized)
        }
    }
}

struct AttentionLabel: View {
    @Environment(\.colorScheme) private var scheme
    let sentence: String

    var body: some View {
        HStack(spacing: 6) {
            StatusDot(color: AppPalette.attention)
            Text(sentence).font(.control).foregroundStyle(AppPalette.of(scheme).ink.color)
        }
        .padding(.horizontal, 10)
        .accessibilityElement(children: .combine)
    }
}

/// The window's content: the timeline on its surface, a hairline, the reading column. Pure SwiftUI, so a plate
/// draws exactly what the window shows. The keyboard lives here: ↑ ↓ or j k choose, Return steps
/// into the moment, Space opens an item large, / searches, Esc backs out one step.
struct TimelineContent: View {
    private enum Pane {
        case timeline, reading
    }

    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let searchActive: Bool
    @State private var pane = Pane.timeline
    @FocusState private var hasKeyboard: Bool

    var body: some View {
        let palette = AppPalette.of(scheme)
        HStack(spacing: 0) {
            TimelineColumn(showsScopes: searchActive || model.isFiltered) {
                pane = .timeline
                hasKeyboard = true
            }
            .frame(width: Metric.timelineWidth)
            .background(palette.surface.color)
            .overlay(alignment: .trailing) { palette.line.color.frame(width: Metric.hairline).ignoresSafeArea() }
            ReadingColumn(highlightsItem: pane == .reading) {
                pane = .reading
                hasKeyboard = true
            }
        }
        .background(palette.canvas.color)
        .overlay {
            if let item = model.inspected { InspectOverlay(item: item) }
        }
        .focusable(interactions: .edit)
        .focused($hasKeyboard)
        .focusEffectDisabled()
        .onKeyPress(phases: .down, action: press)
        .onAppear { hasKeyboard = true }
        .onChange(of: searchActive) { if !searchActive { hasKeyboard = true } }
        .onChange(of: model.selection) { pane = .timeline }
    }

    private func press(_ press: KeyPress) -> KeyPress.Result {
        switch press.key {
        case .upArrow, "k": step(-1)
        case .downArrow, "j": step(1)
        case .return:
            pane = .reading
            if model.itemSelection == nil { model.moveItem(0) }
        case .space: model.toggleInspect()
        case "/": model.focusSearch()
        case .escape:
            if model.inspected != nil {
                model.inspect(nil)
            } else if pane == .reading {
                pane = .timeline
                model.itemSelection = nil
            } else if model.isFiltered {
                model.clearSearch()
            } else {
                return .ignored
            }
        default: return .ignored
        }
        return .handled
    }

    private func step(_ delta: Int) {
        if pane == .reading { model.moveItem(delta) } else { model.move(delta) }
    }
}

private struct TimelineColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot
    let showsScopes: Bool
    let takeKeyboard: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            if showsScopes { ScopeBar() }
            if isSnapshot {
                rows.fixedSize(horizontal: false, vertical: true).frame(minHeight: 0, maxHeight: .infinity, alignment: .top).clipped()
            } else {
                ScrollViewReader { proxy in
                    ScrollView { rows }
                        .onChange(of: model.selection) { _, selection in proxy.scrollTo(selection) }
                }
            }
        }
    }

    @ViewBuilder private var rows: some View {
        let palette = AppPalette.of(scheme)
        if model.sections.isEmpty {
            EmptyTimeline()
        } else {
            LazyVStack(alignment: .leading, spacing: 1) {
                ForEach(model.sections) { section in
                    Text(section.title(now: model.clock.now(), calendar: model.clock.calendar))
                        .font(.dayHeader)
                        .foregroundStyle(palette.ink3.color)
                        .padding(.horizontal, Metric.rowInset)
                        .padding(.top, section.id == model.sections.first?.id ? 8 : 18)
                        .padding(.bottom, 6)
                        .accessibilityAddTraits(.isHeader)
                    ForEach(section.moments) { moment in
                        MomentRow(moment: moment, selected: moment.id == model.selection)
                            .id(moment.id)
                            .onTapGesture {
                                model.selection = moment.id
                                takeKeyboard()
                            }
                    }
                }
            }
            .padding(.horizontal, Metric.gutter)
            .padding(.bottom, Metric.gutter)
        }
    }
}

/// One moment: its real start time, the apps it happened in, and what it was. No range, no count.
private struct MomentRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let moment: Moment
    let selected: Bool
    @State private var hovered = false

    var body: some View {
        let palette = AppPalette.of(scheme)
        // The selected row is a cool grey pill with a hairline edge; the stack's rings take its colour.
        let fill = selected ? palette.selection.color : hovered ? palette.panel.color : palette.surface.color
        let pill = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        HStack(spacing: 10) {
            // Every time in a column is as wide as the widest, so the icons line up.
            Text(model.clock.widestTime).hidden()
                .overlay(alignment: .leading) { Text(model.clock.time(moment.startedAt)).foregroundStyle(palette.ink3.color) }
                .font(.rowTime)
            IconStack(items: moment.leadItems, ring: fill)
                .frame(width: IconStack.width(Metric.icon), alignment: .leading)
            Text(moment.title)
                .font(.rowTitle)
                .foregroundStyle(palette.ink.color)
                .lineLimit(1)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, Metric.rowInset)
        .frame(height: Metric.rowHeight)
        .background(fill, in: pill)
        .overlay { if selected { pill.strokeBorder(palette.border.color.opacity(0.7), lineWidth: Metric.hairline) } }
        .contentShape(.rect)
        .onHover { hovered = $0 }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}

/// Where a search looks. Shown only while the search field has the cursor, or a filter is on.
private struct ScopeBar: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        HStack(spacing: 4) {
            ForEach(SearchScope.allCases) { scope in
                Button(scope.label) { model.scope = scope }
                    .buttonStyle(.plain)
                    .font(.control)
                    .foregroundStyle(scope == model.scope ? palette.ink.color : palette.ink2.color)
                    .padding(.horizontal, 10)
                    .frame(height: 24)
                    .background(scope == model.scope ? palette.selection.color : .clear, in: .rect(cornerRadius: Metric.pillRadius))
                    .contentShape(.rect)
                    .accessibilityAddTraits(scope == model.scope ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, Metric.gutter + 2)
        .padding(.top, 8)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Search in")
    }
}

/// What the timeline says when it has no rows: why, in words, and the one thing to do about it.
private struct EmptyTimeline: View {
    private static let installCommand = "curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh"

    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @State private var copiedCommand = false

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.controlStrong).foregroundStyle(palette.ink.color)
            Text(detail).font(.control).foregroundStyle(palette.ink2.color).fixedSize(horizontal: false, vertical: true)
            if case .failure(.notInstalled) = model.status {
                HStack(spacing: 8) {
                    Text(Self.installCommand)
                        .font(.readingCode)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .foregroundStyle(palette.ink.color)
                        .padding(.horizontal, 10)
                        .frame(height: Metric.controlHeight)
                        .background(palette.panel.color, in: .rect(cornerRadius: Metric.rowRadius))
                        .overlay {
                            RoundedRectangle(cornerRadius: Metric.rowRadius)
                                .strokeBorder(palette.border.color.opacity(0.65), lineWidth: Metric.hairline)
                        }
                    Button(copiedCommand ? "Copied" : "Copy") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(Self.installCommand, forType: .string)
                        copiedCommand = true
                        Task {
                            try? await Task.sleep(for: .seconds(2))
                            copiedCommand = false
                        }
                    }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                }
                .padding(.top, 4)
                Button("Check again") { Task { await model.refresh() } }
                    .buttonStyle(PillButtonStyle())
                    .padding(.top, 2)
            } else if case .failure(.journalUnavailable) = model.status {
                Button("Check again") { Task { await model.refresh() } }
                    .buttonStyle(PillButtonStyle())
                    .padding(.top, 4)
            } else if case .success = model.status, !model.isFiltered {
                Button("Choose what to capture") { model.sheet = .settings }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .padding(.top, 6)
            }
        }
        .padding(Metric.gutter + Metric.rowInset)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var title: String {
        if case .failure(let error) = model.status { return error.sentence }
        return model.isFiltered ? "No matches" : "Nothing captured yet"
    }

    private var detail: String {
        switch model.status {
        case .failure(.notInstalled): "Install the fatfish CLI, then click Check again."
        case .failure(.notInitialized): "Set up fatfish on this Mac to get started."
        case .failure(.journalUnavailable): "Run fatfish status in a terminal to check your key or journal permissions."
        case .failure: "Run fatfish status in a terminal to see why."
        default: model.isFiltered ? "Try fewer or different words." : "fatfish starts when you say so. What it keeps stays on this Mac, encrypted."
        }
    }
}
