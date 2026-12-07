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
                    Text("curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh")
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
                        NSPasteboard.general.setString(
                            "curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh",
                            forType: .string)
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

/// The selected moment, read top to bottom: what it was, then each thing in it.
private struct ReadingColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot
    let highlightsItem: Bool
    let takeKeyboard: () -> Void

    var body: some View {
        Group {
            if let moment = model.selected {
                if isSnapshot {
                    page(moment).fixedSize(horizontal: false, vertical: true)
                } else {
                    ScrollView { page(moment) }.id(moment.id)
                }
            }
        }
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
        .clipped()
    }

    private func page(_ moment: Moment) -> some View {
        let palette = AppPalette.of(scheme)
        return VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 12) {
                IconStack(items: moment.leadItems, ring: palette.canvas.color, size: Metric.headerIcon)
                VStack(alignment: .leading, spacing: 5) {
                    Text(moment.title)
                        .font(.readingTitle)
                        .foregroundStyle(palette.ink.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                    Text("\(model.clock.day(moment.startedAt)) \(model.clock.time(moment.startedAt))")
                        .font(.rowTime)
                        .foregroundStyle(palette.ink3.color)
                }
            }
            .padding(.horizontal, Metric.rowInset)
            .padding(.bottom, 14)
            if isSnapshot {
                itemList(moment, palette: palette)
            } else {
                LazyVStack(alignment: .leading, spacing: 0) {
                    itemList(moment, palette: palette)
                }
            }
            Text("Stored on this Mac, encrypted")
                .font(.quiet)
                .foregroundStyle(palette.ink3.color)
                .padding(.horizontal, Metric.rowInset)
                .padding(.top, 18)
        }
        .padding(.horizontal, Metric.readingInset - Metric.rowInset)
        .padding(.top, 26)
        .padding(.bottom, Metric.readingInset)
        .frame(maxWidth: Metric.readingWidth, alignment: .leading)
    }

    @ViewBuilder
    private func itemList(_ moment: Moment, palette: AppPalette) -> some View {
        ForEach(moment.items) { item in
            if item.id != moment.items.first?.id {
                palette.line.color
                    .frame(height: Metric.hairline)
                    .padding(.leading, Metric.rowInset + Metric.entryIndent)
                    .padding(.trailing, Metric.rowInset)
            }
            ItemEntry(item: item, highlighted: highlightsItem && item.id == model.itemSelection)
                .onTapGesture {
                    model.itemSelection = item.id
                    takeKeyboard()
                }
        }
    }
}

private struct ItemEntry: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let item: MomentItem
    let highlighted: Bool

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: Metric.entryIndent - Metric.icon) {
                ItemIcon(item: item).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 3.5 }
                Text(item.title).font(.entryTitle).foregroundStyle(palette.ink.color).lineLimit(2)
                Spacer(minLength: 12)
                Text(model.clock.time(item.capturedAt)).font(.rowTime).foregroundStyle(palette.ink3.color)
            }
            // What the item holds sits under its title, clear of the icon column.
            VStack(alignment: .leading, spacing: 8) {
                if item.hasImage {
                    AppshotFrame(item: item, picture: model.pictures[item.id])
                        .frame(maxWidth: Metric.pictureWidth, alignment: .leading)
                        .padding(.vertical, 4)
                        .onAppear { model.pictureAppeared(item.id) }
                        .onDisappear { model.pictureDisappeared(item.id) }
                        .task(id: item.id) { await model.ensurePicture(for: item) }
                        .onTapGesture { model.inspect(item) }
                        .accessibilityAddTraits(.isButton)
                        .accessibilityLabel("Picture of \(item.title)")
                }
                if !item.body.isEmpty {
                    Text(item.body)
                        .font(item.kind == .code ? .readingCode : .readingBody)
                        .lineSpacing(Metric.bodyLineSpacing)
                        .foregroundStyle(palette.ink2.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .modifier(SelectableText())
                }
                if let provenance = item.provenance {
                    Text(provenance).font(.quiet).foregroundStyle(palette.ink3.color)
                }
            }
            .padding(.leading, Metric.entryIndent)
        }
        .padding(.horizontal, Metric.rowInset)
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(highlighted ? palette.selection.color : .clear, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .contentShape(.rect)
    }
}

/// A window's picture, framed. A made-up journal keeps none, so its windows are drawn instead.
/// Until a real picture is read, the frame holds a quiet sketch of a window.
struct AppshotFrame: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let item: MomentItem
    let picture: NSImage?

    var body: some View {
        let palette = AppPalette.of(scheme)
        let card = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        Group {
            if let picture {
                Image(nsImage: picture).resizable().scaledToFit()
            } else if model.isSynthetic, let drawn = SyntheticFatfishData.pictures[item.id] {
                MiniWindow(picture: drawn, title: item.title)
            } else {
                VStack(alignment: .leading, spacing: 9) {
                    HStack(spacing: 5) {
                        ForEach(0..<3, id: \.self) { _ in Circle().fill(palette.border.color).frame(width: 7, height: 7) }
                        Text(item.title).font(.quiet).foregroundStyle(palette.ink3.color).lineLimit(1).padding(.leading, 6)
                    }
                    ForEach([0.82, 0.64, 0.74, 0.38], id: \.self) { width in
                        GeometryReader { proxy in
                            Capsule().fill(palette.border.color.opacity(0.7)).frame(width: proxy.size.width * width)
                        }
                        .frame(height: 7)
                    }
                    Spacer(minLength: 0)
                }
                .padding(12)
                .aspectRatio(16 / 10, contentMode: .fit)
                .background(palette.surface.color)
            }
        }
        .clipShape(card)
        .overlay { card.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
        .compositingGroup()
        .shadow(color: .black.opacity(scheme == .dark ? 0.3 : 0.06), radius: 8, y: 3)
        .contentShape(.rect)
    }
}

/// One item, large, with its whole text. A click outside it, Space or Esc closes it.
private struct InspectOverlay: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let item: MomentItem

    var body: some View {
        let palette = AppPalette.of(scheme)
        ZStack {
            Color.black.opacity(0.45).onTapGesture { model.inspect(nil) }
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 8) {
                    ItemIcon(item: item)
                    Text(item.title).font(.sheetTitle).foregroundStyle(palette.ink.color).lineLimit(1)
                    Spacer(minLength: 8)
                    Text(model.clock.time(item.capturedAt)).font(.rowTime).foregroundStyle(palette.ink3.color)
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        if item.hasImage { AppshotFrame(item: item, picture: model.inspectedPicture ?? model.pictures[item.id]) }
                        Text(model.inspectedText ?? item.body)
                            .font(item.kind == .code ? .readingCode : .readingBody)
                            .lineSpacing(Metric.bodyLineSpacing)
                            .foregroundStyle(palette.ink2.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                    }
                }
                if let provenance = item.provenance { Text(provenance).font(.quiet).foregroundStyle(palette.ink3.color) }
            }
            .padding(24)
            .frame(maxWidth: 760, maxHeight: 560)
            .background(palette.elevated.color, in: .rect(cornerRadius: Metric.cardRadius))
            .overlay { RoundedRectangle(cornerRadius: Metric.cardRadius).strokeBorder(palette.border.color, lineWidth: 1) }
            .padding(32)
        }
        .accessibilityAddTraits(.isModal)
    }
}

/// ⌘N: a note, stored as the notes source stores them.
struct QuickNoteView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @State private var text = ""
    @State private var refusal: String?
    @State private var isSaving = false
    @FocusState private var editing: Bool

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 12) {
            Text("New note").font(.sheetTitle).foregroundStyle(palette.ink.color)
            TextEditor(text: $text)
                .font(.readingBody)
                .scrollContentBackground(.hidden)
                .padding(8)
                .background(palette.canvas.color, in: .rect(cornerRadius: Metric.rowRadius))
                .overlay { RoundedRectangle(cornerRadius: Metric.rowRadius).strokeBorder(palette.border.color, lineWidth: 1) }
                .frame(height: 140)
                .focused($editing)
            HStack(spacing: 8) {
                if let refusal { Text(refusal).font(.control).foregroundStyle(palette.ink2.color) }
                Spacer(minLength: 0)
                Button("Cancel") { model.sheet = nil }
                    .buttonStyle(PillButtonStyle())
                    .keyboardShortcut(.cancelAction)
                    .disabled(isSaving)
                Button("Save") {
                    guard !isSaving else { return }
                    isSaving = true
                    Task {
                        let outcome = await model.saveNote(text)
                        isSaving = false
                        refusal = outcome.isStored ? nil : outcome.sentence
                    }
                }
                .buttonStyle(PillButtonStyle(kind: .primary))
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(isSaving || text.allSatisfy(\.isWhitespace))
            }
        }
        .padding(20)
        .frame(width: 460)
        .background(palette.elevated.color)
        .onAppear { editing = true }
    }
}
