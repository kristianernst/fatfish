import AppKit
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
            .frame(
                minWidth: Metric.minWindow.width,
                idealWidth: Metric.window.width,
                minHeight: Metric.minWindow.height,
                idealHeight: Metric.window.height)
            .overlay {
                LiquidGlassMenuHost()
            }
            .overlay(alignment: .bottom) {
                if let toast = model.toast {
                    QuietToastBanner(message: toast)
                        .padding(.bottom, 18)
                        .transition(.opacity.combined(with: .move(edge: .bottom)))
                }
            }
            .animation(Motion.quick, value: model.toast)
            .confirmationDialog(
                model.pendingForgetTarget?.confirmationTitle ?? "Forget capture?",
                isPresented: Binding(
                    get: { model.pendingForgetTarget != nil },
                    set: { if !$0 { model.pendingForgetTarget = nil } }
                ),
                titleVisibility: .visible
            ) {
                Button("Forget for good", role: .destructive) {
                    Task { await model.executePendingForget() }
                }
                Button("Cancel", role: .cancel) {
                    model.pendingForgetTarget = nil
                }
            } message: {
                Text(model.pendingForgetTarget?.confirmationMessage ?? "")
            }
            .toolbar { toolbar }
            .onChange(of: model.showsInterview) { _, visible in
                if !visible { Task { await model.refreshDeferredTimeline() } }
            }
            .sheet(item: $model.sheet) { sheet in
                Group {
                    switch sheet {
                    case .settings: SettingsSheetView()
                    case .note: QuickNoteView()
                    case .savedTasks: SavedTasksSheet()
                    }
                }
                // Every sheet stands on Liquid Glass: vibrancy under a calm veil, solid when reduced.
                .presentationBackground { WindowBackdrop(surface: .sheet) }
            }
            .onChange(of: model.searchRequests) {
                if !model.showsFirstRunSetup && !(model.isShowingOnboard && model.onboard.isOpen) {
                    if model.lightboxItem != nil { model.closeLightbox() }
                    searchFocused = true
                }
            }
            .task(id: [model.query, model.scope.rawValue]) {
                // Typing settles before fatfish is asked; status stays on its own refresh loop.
                if !model.query.isEmpty { try? await Task.sleep(for: .milliseconds(180)) }
                if !Task.isCancelled { await model.refreshTimeline() }
            }
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                // Back from System Settings, a permission may have changed.
                Task { await model.refreshStatus() }
            }
            .pollPermissions(
                active: !model.showsFirstRunSetup && model.needsPermissionAttention,
                interval: .seconds(2)
            )
    }

    /// Keep a single search host for the lifetime of the window. Recreating
    /// .searchable on every return from an interview retains a TextKit
    /// editor per visit. Hide its toolbar item and clear focus while away.
    private var hidesSearch: Bool {
        model.showsFirstRunSetup || (model.isShowingOnboard && model.onboard.isOpen)
    }

    private var content: some View {
        @Bindable var model = model
        let showsSetup = model.showsFirstRunSetup
        let showsOnboard = model.showsInterview
        return ZStack {
            if showsSetup {
                FirstRunSetupView().transition(.opacity)
            } else {
                // Preserve an existing timeline's position, but skip a hidden
                // timeline entirely when launching straight into an interview.
                if !showsOnboard || !model.sections.isEmpty {
                    TimelineContent(searchActive: searchFocused)
                        .overlay(alignment: .bottom) { PermissionToastHost() }
                        .opacity(showsOnboard ? 0 : 1)
                        .disabled(showsOnboard)
                        .accessibilityHidden(showsOnboard)
                        .allowsHitTesting(!showsOnboard)
                }
                if showsOnboard || model.onboard.sessionGeneration > 0 {
                    // Reuse the scroll host, with no draft contents, between
                    // interviews. Keep the first timeline launch lightweight.
                    OnboardView(presented: showsOnboard)
                        .opacity(showsOnboard ? 1 : 0)
                        .disabled(!showsOnboard)
                        .accessibilityHidden(!showsOnboard)
                        .allowsHitTesting(showsOnboard)
                }
            }
        }
        // Restrict the window-wide crossfade to setup. Interview text
        // editors can be released immediately, even in an occluded window.
        .animation(Motion.reduced, value: showsSetup)
        .searchable(text: $model.query, placement: .toolbar, prompt: "Search")
        .searchFocused($searchFocused)
        .onChange(of: hidesSearch) { if hidesSearch { searchFocused = false } }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        @Bindable var model = model
        ToolbarItem(placement: .navigation) {
            ScopeBar(selection: $model.scope)
        }
        .sharedBackgroundVisibility(.hidden)
        .hidden(hidesSearch)
        if !model.showsFirstRunSetup, let sentence = model.sourceAttention {
            ToolbarItem(placement: .navigation) {
                AttentionLabel(sentence: sentence) { model.openSettings(.sources) }
            }
        }
        ToolbarSpacer(.flexible)
        DefaultToolbarItem(kind: .search, placement: .automatic)
            .hidden(hidesSearch)
        ToolbarItemGroup(placement: .automatic) {
            if !model.showsFirstRunSetup, let update = model.updateState.availableUpdate {
                ToolbarIconButton(
                    title: "Update to \(update.version.description)",
                    symbol: "arrow.down.circle",
                    badge: .live
                ) {
                    model.openSettings(.updates)
                }
            }
            if !model.showsFirstRunSetup && !model.isNotInitialized {
                SourcesToolbarTrigger()
            }
            // With a task open, the same button, filled, goes back to the timeline and returns.
            if model.isShowingOnboard, model.onboard.isOpen {
                ToolbarIconButton(
                    title: "Back to the timeline",
                    symbol: "text.bubble.fill",
                    isActive: true
                ) {
                    model.isShowingOnboard = false
                }
            } else {
                Button {
                    Task { await model.explainTask() }
                } label: {
                    DreamyOrb(phase: model.onboard.flow.phase, diameter: 18, stillImage: !model.onboard.flow.showsHUD)
                        .accessibilityHidden(true)
                        .frame(width: Metric.iconButton, height: Metric.iconButton)
                        .contentShape(.circle)
                }
                .buttonStyle(.plain)
                .help("Explain a task · /onboard (\(model.onboardShortcut.displayLabel))")
                .accessibilityLabel("Explain a task")
                .contextMenu {
                    Button("Explain a task…") { Task { await model.explainTask() } }
                    Button("Saved tasks…") { model.openSavedTasks() }
                }
                .disabled(model.isNotInitialized)
            }
            ToolbarIconButton(
                title: "New note (⌘N)",
                symbol: "square.and.pencil"
            ) {
                model.sheet = .note
            }
            .disabled(model.isNotInitialized)
            ToolbarIconButton(
                title: "Settings (⌘,)",
                symbol: "gearshape"
            ) {
                model.openSettings()
            }
        }
    }
}

struct AttentionLabel: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let sentence: String
    var action: (() -> Void)? = nil

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let label = HStack(spacing: 6) {
            StatusDot(color: palette.attention)
            Text(sentence)
                .font(.control)
                .foregroundStyle(palette.ink.color)
                .lineLimit(1)
        }
        .padding(.horizontal, 10)
        .contentShape(.capsule)
        if let action {
            Button(action: action) { label }
                .buttonStyle(.plain)
                .help("Open Settings")
                .accessibilityHint("Opens Settings")
        } else {
            label.accessibilityElement(children: .combine)
        }
    }
}

extension AppModel {
    /// The timeline and reading column side by side. Not while the first status is on its way, and
    /// not when there is nothing at all to list: then the whole window is one empty canvas.
    var showsTimelineSplit: Bool {
        !(status == nil && !isSynthetic) && !(displayedSections.isEmpty && !isFiltered)
    }
}

/// The window's content: the timeline on its frosted rail beside the reading column, parted by
/// tonal surface and breathing room rather than a dividing line. Pure SwiftUI, so a plate draws
/// exactly what the window shows. The keyboard lives here: ↑ ↓ or j k choose, Home End and Page
/// Up Page Down jump, Tab switches column, Return steps into the moment, Space opens an item
/// large, / searches, Esc backs out one step.
struct TimelineContent: View {
    private enum Pane {
        case timeline, reading
    }

    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var isSnapshot
    let searchActive: Bool
    @State private var pane = Pane.timeline
    @FocusState private var hasKeyboard: Bool

    var body: some View {
        Group {
            if model.showsTimelineSplit {
                GeometryReader { proxy in
                    let sidebarWidth = Metric.clampedTimelineWidth(model.sidebarWidth, windowWidth: proxy.size.width)
                    HStack(spacing: 0) {
                        TimelineColumn {
                            pane = .timeline
                            hasKeyboard = true
                        }
                        .frame(width: sidebarWidth)
                        .background { WindowBackdrop(surface: .sidebar).ignoresSafeArea() }
                        .overlay(alignment: .trailing) {
                            if !isSnapshot {
                                SidebarResizeHandle(
                                    width: sidebarWidth,
                                    windowWidth: proxy.size.width,
                                    onChange: { model.sidebarWidth = $0 },
                                    onCommit: { model.saveSidebarWidth() },
                                    onReset: {
                                        withAnimation(reduceMotion ? Motion.reduced : Motion.quick) {
                                            model.resetSidebarWidth()
                                        }
                                    }
                                )
                                .offset(x: 4)
                            }
                        }
                        .zIndex(1)
                        ZStack {
                            ReadingColumn(highlightsItem: pane == .reading) {
                                pane = .reading
                                hasKeyboard = true
                            }
                            .accessibilityHidden(model.inspected != nil || model.lightboxItem != nil)

                            if let item = model.lightboxItem {
                                LightboxView(item: item).transition(.opacity)
                            } else if let item = model.inspected {
                                InspectOverlay(item: item).transition(.opacity)
                            }
                        }
                        .overlay(alignment: .bottom) {
                            if model.hasMultiSelection && model.lightboxItem == nil && model.inspected == nil {
                                MultiSelectionBar()
                                    .padding(.bottom, 18)
                                    .transition(.opacity.combined(with: .move(edge: .bottom)))
                            }
                        }
                        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: model.hasMultiSelection)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: model.inspected?.id)
                        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: model.lightboxItem?.id)
                    }
                    .coordinateSpace(name: "timelineSplit")
                }
            } else if model.status == nil && !model.isSynthetic {
                // The bare ground while the first status returns, so no empty state flashes by.
                Color.clear
            } else {
                EmptyTimelineCanvas()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background { WindowBackdrop(surface: .canvas).ignoresSafeArea() }
        .overlay {
            if !model.showsTimelineSplit {
                if let item = model.lightboxItem {
                    LightboxView(item: item).transition(.opacity)
                } else if let item = model.inspected {
                    InspectOverlay(item: item).transition(.opacity)
                }
            }
        }
        .focusable(interactions: .edit)
        .focused($hasKeyboard)
        .focusEffectDisabled()
        .onKeyPress(phases: .down, action: press)
        .onAppear { hasKeyboard = !model.isShowingOnboard }
        .onChange(of: model.isShowingOnboard) { hasKeyboard = !model.isShowingOnboard }
        .onChange(of: searchActive) { if !searchActive && !model.isShowingOnboard { hasKeyboard = true } }
        .onChange(of: model.selection) {
            pane = .timeline
            if model.lightboxItem != nil { model.closeLightbox() }
            if model.inspected != nil { model.inspect(nil) }
        }
        // A closed sheet or overlay hands the keyboard back, so the arrows work without a click.
        .onChange(of: model.sheet) { _, sheet in if sheet == nil && !model.isShowingOnboard { hasKeyboard = true } }
        .onChange(of: model.inspected) { _, item in if item == nil && !model.isShowingOnboard { hasKeyboard = true } }
        .onChange(of: model.lightboxItem) { _, item in if item == nil && !model.isShowingOnboard { hasKeyboard = true } }
    }

    private func press(_ press: KeyPress) -> KeyPress.Result {
        if model.activeMenu != nil {
            if press.key == .escape {
                model.dismissMenu()
                return .handled
            }
            return .ignored
        }
        // Trap navigation keys while LightboxView is open so arrows/j/k/Tab/Return cannot act
        // on the background timeline; allow Command shortcuts (⌘F, ⌘G, ⌘C, ⌘+, ⌘−, ⌘0) through.
        if model.lightboxItem != nil {
            if press.modifiers.contains(.command) { return .ignored }
            if press.key == .escape {
                model.closeLightbox()
                return .handled
            }
            return .handled
        }
        // Trap navigation keys while InspectOverlay is open so arrows/j/k/Tab/Return cannot act
        // on the background timeline; allow Command shortcuts (e.g. ⌘C) through for text selection.
        if model.inspected != nil {
            if press.modifiers.contains(.command) { return .ignored }
            switch press.key {
            case .escape, .space:
                model.inspect(nil)
                return .handled
            default:
                return .handled
            }
        }
        switch press.key {
        case .upArrow, "k": step(-1)
        case .downArrow, "j": step(1)
        case .pageUp: step(-10)
        case .pageDown: step(10)
        case .home: step(-count)
        case .end: step(count)
        case .tab where press.modifiers.isEmpty:
            pane = pane == .timeline ? .reading : .timeline
            if pane == .reading, model.itemSelection == nil { model.moveItem(0) }
        case .return:
            pane = .reading
            if model.itemSelection == nil { model.moveItem(0) }
        case .space:
            openSelectedOrFirstItem()
        case "/": model.focusSearch()
        case .escape:
            if model.lightboxItem != nil {
                model.closeLightbox()
            } else if model.inspected != nil {
                model.inspect(nil)
            } else if model.hasMultiSelection {
                model.clearMultiSelection()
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

    /// Space opens pictured items in the multimodal Lightbox and non-pictured items in InspectOverlay.
    private func openSelectedOrFirstItem() {
        guard let items = model.selected?.readingItems else { return }
        let target = items.first { $0.id == model.itemSelection }
            ?? items.first(where: \.hasImage)
            ?? items.first
        guard let target else { return }
        if target.hasImage {
            model.inspect(nil)
            model.openLightbox(for: target)
        } else {
            model.inspect(target)
        }
    }

    /// As many steps as the focused column has rows: enough to reach either end.
    private var count: Int {
        pane == .reading ? model.selected?.items.count ?? 0 : model.displayedSections.reduce(0) { $0 + $1.moments.count }
    }

    private func step(_ delta: Int) {
        if pane == .reading { model.moveItem(delta) } else { model.move(delta) }
    }
}

private struct TimelineColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    let takeKeyboard: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            if !model.selectedAppFilters.isEmpty { AppFilterChip() }
            if let error = model.timelineError, !model.sections.isEmpty {
                TimelineErrorBanner(error: error)
            }
            if isSnapshot {
                rows.fixedSize(horizontal: false, vertical: true).frame(minHeight: 0, maxHeight: .infinity, alignment: .top).clipped()
            } else {
                ScrollViewReader { proxy in
                    ScrollView {
                        rows.frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .onChange(of: model.selection) { _, selection in proxy.scrollTo(selection) }
                }
            }
        }
    }

    @ViewBuilder private var rows: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let displayed = model.displayedSections
        if displayed.isEmpty {
            EmptyTimeline()
        } else {
            LazyVStack(alignment: .leading, spacing: 2) {
                ForEach(displayed) { section in
                    Text(section.title(now: model.clock.now(), calendar: model.clock.calendar))
                        .font(.dayHeader)
                        .foregroundStyle(palette.ink3.color)
                        .padding(.horizontal, Metric.rowInset)
                        .padding(.top, section.id == displayed.first?.id ? 10 : 20)
                        .padding(.bottom, 6)
                        .accessibilityAddTraits(.isHeader)
                    ForEach(section.moments) { moment in
                        let inBatch = model.hasMultiSelection && model.selectedMomentIDs.contains(moment.id)
                        MomentRow(
                            moment: moment,
                            selected: moment.id == model.selection || inBatch,
                            checked: inBatch
                        )
                            .id(moment.id)
                            .onTapGesture { choose(moment) }
                            .onSecondaryClick { point in
                                takeKeyboard()
                                model.openMomentMenu(moment, at: point)
                            }
                            .accessibilityAction { choose(moment) }
                    }
                }
            }
            .padding(.horizontal, Metric.gutter)
            .padding(.bottom, Metric.gutter)
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Timeline")
        }
    }

    private func choose(_ moment: Moment) {
        let flags = NSEvent.modifierFlags
        model.chooseMoment(
            moment,
            command: flags.contains(.command),
            shift: flags.contains(.shift)
        )
        takeKeyboard()
    }
}

/// Floating Liquid Glass action capsule shown when multiple moments are selected (⌘-click or ⇧-click).
private struct MultiSelectionBar: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hoveredLink = false
    @State private var hoveredCopy = false
    @State private var hoveredClear = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let moments = model.selectedMoments
        HStack(spacing: 6) {
            Text("\(moments.count) moments")
                .font(.compactControl.weight(.semibold))
                .foregroundStyle(palette.ink.color)
                .monospacedDigit()
                .padding(.leading, 8)
                .padding(.trailing, 4)

            Button {
                model.copyLink(for: moments)
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "link")
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text("Copy link")
                        .font(.compactControl)
                }
                .foregroundStyle(palette.ink.color)
                .padding(.horizontal, 10)
                .frame(height: Metric.compactControlHeight)
                .background(hoveredLink ? palette.selection.color : palette.quietFill, in: .capsule)
                .contentShape(.capsule)
            }
            .buttonStyle(.plain)
            .onHover { hoveredLink = $0 }
            .help("Copy fatfish:// link for selected moments (⇧⌘L)")

            Button {
                Task { await model.copyAgentPrompt(for: moments) }
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "doc.on.doc")
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text("Copy context")
                        .font(.compactControl)
                }
                .foregroundStyle(palette.ink.color)
                .padding(.horizontal, 10)
                .frame(height: Metric.compactControlHeight)
                .background(hoveredCopy ? palette.selection.color : palette.quietFill, in: .capsule)
                .contentShape(.capsule)
            }
            .buttonStyle(.plain)
            .onHover { hoveredCopy = $0 }
            .help("Copy combined, chronologically ordered sanitized context for selected moments")

            Button {
                model.clearMultiSelection()
            } label: {
                Image(systemName: "xmark")
                    .font(.metaIcon)
                    .foregroundStyle(hoveredClear ? palette.ink.color : palette.ink3.color)
                    .frame(width: Metric.compactControlHeight, height: Metric.compactControlHeight)
                    .background(hoveredClear ? palette.hoverFill : .clear, in: .circle)
                    .contentShape(.circle)
            }
            .buttonStyle(.plain)
            .onHover { hoveredClear = $0 }
            .help("Clear selection (Esc)")
            .accessibilityLabel("Clear multi-selection")
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 5)
        .glassSurface(in: .capsule, style: .menu)
        .shadow(color: .black.opacity(scheme == .dark ? 0.36 : 0.14), radius: 16, y: 8)
    }
}

/// One moment: its real start time, the apps it happened in, and what it was. No range, no count.
private struct MomentRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let moment: Moment
    let selected: Bool
    var checked: Bool = false
    @State private var hovered = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        // At rest the frosted rail shows through. The stack's rings stay opaque, so tucked tiles
        // never show through each other.
        let fill = selected ? palette.selection.color : hovered ? palette.hoverFill : .clear
        let ring = selected ? palette.selection.color : hovered ? palette.panel.color : palette.surface.color
        HStack(spacing: 10) {
            // Every time in a column is as wide as the widest, so the icons line up.
            Text(model.clock.widestTime).hidden()
                .overlay(alignment: .leading) { Text(model.clock.time(moment.startedAt)).foregroundStyle(palette.ink3.color) }
                .font(.rowTime)
            IconStack(items: moment.leadItems, ring: ring)
                .frame(width: IconStack.width(Metric.icon), alignment: .leading)
            Text(moment.title)
                .font(selected ? .rowTitleSelected : .rowTitle)
                .foregroundStyle(selected || hovered ? palette.ink.color : palette.ink2.color)
                .lineLimit(1)
            Spacer(minLength: 4)
            if checked {
                Image(systemName: "checkmark.circle.fill")
                    .font(.metaIcon)
                    .foregroundStyle(palette.live.color)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, Metric.rowInset)
        .frame(height: Metric.rowHeight)
        .background(fill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .contentShape(.rect)
        .onHover { hovered = $0 }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}

/// Invisible seam handle that lets a person drag the timeline rail wider or narrower within
/// comfortable bounds, with a quiet centered grabber pill only while hovering or dragging.
private struct SidebarResizeHandle: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let width: CGFloat
    let windowWidth: CGFloat
    let onChange: (CGFloat) -> Void
    let onCommit: () -> Void
    let onReset: () -> Void

    @State private var hovered = false
    @State private var dragStartWidth: CGFloat?
    @State private var cursorPushed = false

    private var active: Bool { hovered || dragStartWidth != nil }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        ZStack {
            Color.clear
            Capsule()
                .fill(palette.ink3.color.opacity(dragStartWidth != nil ? 0.65 : hovered ? 0.35 : 0))
                .frame(width: 2, height: 36)
        }
        .frame(width: 8)
        .frame(maxHeight: .infinity)
        .contentShape(.rect)
        .onHover { isHovering in
            hovered = isHovering
            syncCursor()
        }
        .gesture(
            DragGesture(minimumDistance: 1, coordinateSpace: .named("timelineSplit"))
                .onChanged { value in
                    if dragStartWidth == nil {
                        dragStartWidth = width
                        syncCursor()
                    }
                    let origin = dragStartWidth ?? width
                    onChange(Metric.clampedTimelineWidth(origin + value.translation.width, windowWidth: windowWidth))
                }
                .onEnded { _ in
                    dragStartWidth = nil
                    syncCursor()
                    onCommit()
                }
        )
        .onTapGesture(count: 2) {
            onReset()
        }
        .onDisappear {
            if cursorPushed {
                NSCursor.pop()
                cursorPushed = false
            }
        }
        .accessibilityElement()
        .accessibilityLabel("Resize timeline sidebar")
        .accessibilityValue("\(Int(width)) points")
        .accessibilityAdjustableAction { direction in
            let step: CGFloat = direction == .increment ? 20 : -20
            onChange(Metric.clampedTimelineWidth(width + step, windowWidth: windowWidth))
            onCommit()
        }
    }

    private func syncCursor() {
        if active && !cursorPushed {
            NSCursor.resizeLeftRight.push()
            cursorPushed = true
        } else if !active && cursorPushed {
            NSCursor.pop()
            cursorPushed = false
        }
    }
}

private extension SearchScope {
    var expandedWidth: CGFloat {
        switch self {
        case .all: 52
        case .notes, .code: 68
        case .appshots, .pictures: 84
        }
    }

    var symbol: String {
        switch self {
        case .all: "square.grid.2x2"
        case .appshots: "macwindow"
        case .notes: "note.text"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .pictures: "photo"
        }
    }
}

/// Keep the toolbar footprint constant as the selected segment opens.
struct ScopeBar: View {
    @Binding var selection: SearchScope
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let collapsedWidth = (184 - selection.expandedWidth) / CGFloat(SearchScope.allCases.count - 1)
        HStack(spacing: 0) {
            ForEach(SearchScope.allCases) { scope in
                let selected = selection == scope
                Button {
                    selection = scope
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: scope.symbol)
                            .font(.compactControl)
                            .frame(width: 16)
                        if selected {
                            Text(scope.label)
                                .font(.compactControl)
                                .fixedSize()
                                .transition(.opacity)
                        }
                    }
                    .foregroundStyle(selected ? Color(nsColor: .alternateSelectedControlTextColor) : palette.ink2.color)
                    .frame(width: selected ? scope.expandedWidth : collapsedWidth, height: 26)
                    .clipped()
                    .background(selected ? Color(nsColor: .selectedContentBackgroundColor) : .clear, in: .capsule)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .help(scope.label)
                .accessibilityLabel(scope.label)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .padding(2)
        .fixedSize()
        .glassSurface(style: .subtle)
        .animation(reduceMotion ? nil : Motion.settle, value: selection)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Filter timeline")
    }
}

private struct AppFilterChip: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(AppModel.self) private var model

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        HStack(spacing: 6) {
            Image(systemName: "square.grid.2x2")
                .font(.metaIcon)
                .foregroundStyle(palette.ink3.color)
                .accessibilityHidden(true)
            Text(model.activeAppFilterSummary)
                .font(.quiet)
                .foregroundStyle(palette.ink2.color)
                .lineLimit(1)
            Button {
                model.clearAppFilters()
            } label: {
                Image(systemName: "xmark")
                    .font(.badge)
                    .foregroundStyle(palette.ink3.color)
                    .frame(width: 16, height: 16)
            }
            .buttonStyle(.plain)
            .help("Clear app filter")
            .accessibilityLabel("Clear app filter")
        }
        .padding(.horizontal, 8)
        .frame(height: 22)
        .background(palette.quietFill, in: .capsule)
        .padding(.horizontal, Metric.gutter)
        .padding(.top, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A missing grant is announced once per change, not on every permission poll.
private struct PermissionToastHost: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @State private var dismissed: String?

    var body: some View {
        let message = model.permissionAttention
        ZStack {
            if let message, dismissed != message, model.toast == nil, model.sheet == nil {
                PermissionToast(message: message) {
                    dismissed = message
                }
                .padding(.bottom, 18)
                .task {
                    AccessibilityNotification.Announcement(message).post()
                    guard !voiceOver else { return }
                    try? await Task.sleep(for: .seconds(8))
                    if !Task.isCancelled { dismissed = message }
                }
                .id(message)
                .transition(.opacity)
            }
        }
        .onChange(of: message) { dismissed = nil }
        .animation(Motion.reduced, value: dismissed)
        .animation(Motion.reduced, value: message)
    }
}

struct PermissionToast: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let message: String
    let dismiss: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        HStack(spacing: 10) {
            StatusDot(color: palette.attention)
            Text(message).foregroundStyle(palette.ink.color)
            Button("Settings") {
                dismiss()
                model.openSettings(.permissions)
            }
            .buttonStyle(PillButtonStyle(compact: true))
            .accessibilityLabel("Open permission settings")
            Button(action: dismiss) {
                Image(systemName: "xmark")
                    .foregroundStyle(palette.ink2.color)
                    .frame(width: 24, height: 24)
                    .contentShape(.circle)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss")
        }
        .font(.compactControl)
        .padding(.leading, 14)
        .padding(.trailing, 6)
        .padding(.vertical, 6)
        .glassSurface(style: .menu)
        .shadow(color: .black.opacity(0.12), radius: 12, y: 4)
    }
}

/// What the timeline says when it has no rows: why, in a few words, and the one thing to do about it.
private struct EmptyTimeline: View {
    private static let installCommand = "curl -fsSL https://github.com/kristianernst/fatfish/releases/latest/download/install-release.sh | sh"

    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var copiedCommand = false
    /// How far the words sit in from the column's edge; the full-window canvas centres them instead.
    var inset = Metric.gutter + Metric.rowInset
    var centered = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: centered ? .center : .leading, spacing: 8) {
            Text(title).font(.emptyTitle).foregroundStyle(palette.ink.color)
            if let detail {
                Text(detail).font(.control).foregroundStyle(palette.ink2.color).fixedSize(horizontal: false, vertical: true)
            }
            actions(palette)
        }
        .multilineTextAlignment(centered ? .center : .leading)
        .padding(inset)
        .frame(maxWidth: .infinity, alignment: centered ? .center : .leading)
    }

    @ViewBuilder private func actions(_ palette: AppPalette) -> some View {
        if case .failure(.notInstalled) = model.status {
            HStack(spacing: 4) {
                Text(Self.installCommand)
                    .font(.readingCode)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .foregroundStyle(palette.ink.color)
                    .padding(.horizontal, 10)
                    .frame(height: Metric.controlHeight)
                    .background(palette.quietFill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
                IconButton(
                    title: copiedCommand ? "Copied" : "Copy install command",
                    symbol: copiedCommand ? "checkmark" : "doc.on.doc",
                    action: copy)
            }
            .padding(.top, 4)
            retry.padding(.top, 2)
        } else if case .failure(.journalUnavailable) = model.status {
            retry.padding(.top, 4)
        } else if model.timelineError != nil {
            retry.padding(.top, 4)
        } else if case .success(let health) = model.status, !model.isFiltered {
            if health.sources.contains(where: \.isOn) {
                Button("New note") { model.sheet = .note }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .padding(.top, 6)
            } else {
                Button("Capture settings") { model.openSettings(.sources) }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .padding(.top, 6)
            }
        } else if model.isFiltered {
            Button(RPCRequest.words(model.query).isEmpty ? "Show all" : "Clear search") { model.clearSearch() }
                .buttonStyle(PillButtonStyle())
                .padding(.top, 6)
        }
    }

    private var retry: some View {
        Button { Task { await model.manualRefresh() } } label: { Label("Retry", systemImage: "arrow.clockwise") }
            .buttonStyle(PillButtonStyle())
    }

    private func copy() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(Self.installCommand, forType: .string)
        copiedCommand = true
        AccessibilityNotification.Announcement("Copied").post()
        Task {
            try? await Task.sleep(for: .seconds(2))
            copiedCommand = false
        }
    }

    private var title: String {
        if case .failure(let error) = model.status { return error.sentence }
        if let error = model.timelineError { return error.sentence }
        if model.scope == .pictures {
            return RPCRequest.words(model.query).isEmpty ? "No pictures yet" : "No matching pictures"
        }
        return model.isFiltered ? "No matches" : "Nothing yet"
    }

    private var detail: String? {
        if let error = model.timelineError {
            return error == .journalUnavailable ? "Check the folder and key permissions." : nil
        }
        if model.scope == .pictures {
            guard RPCRequest.words(model.query).isEmpty else { return nil }
            if case .success = model.status {
                return "Window captures with pictures and image notes appear here."
            }
            return nil
        }
        return switch model.status {
        case .failure(.notInstalled): "Install the fatfish CLI:"
        case .failure(.journalUnavailable): "Check the folder and key permissions."
        case .failure: nil
        case .success where model.isFiltered: nil
        case .success(let health) where health.sources.contains(where: \.isOn):
            "Press \(model.captureShortcut.displayLabel) to capture a window."
        default: "Turn on capture to start collecting your work."
        }
    }
}

/// Inline banner surfaced at the top of the timeline column whenever a refresh/search error occurs
/// while existing rows are on screen, so failures are never hidden silently.
private struct TimelineErrorBanner: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let error: FatfishError

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle")
                .font(.control)
                .foregroundStyle(palette.ink2.color)
                .accessibilityHidden(true)
            Text(error.sentence)
                .font(.quiet)
                .foregroundStyle(palette.ink.color)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            Button("Retry") { Task { await model.manualRefresh() } }
                .buttonStyle(PillButtonStyle(compact: true))
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(palette.quietFill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .padding(.horizontal, Metric.gutter)
        .padding(.top, 8)
        .accessibilityElement(children: .contain)
    }
}

/// The whole window, when nothing exists yet: a glass medallion and a few words, centred on the
/// window's own ground. No card, no edge.
private struct EmptyTimelineCanvas: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(spacing: 12) {
            Image(systemName: "fish")
                .font(.emptySymbol)
                .foregroundStyle(palette.icon.color)
                .frame(width: 56, height: 56)
                .glassSurface(in: .circle, style: .subtle)
                .accessibilityHidden(true)
            EmptyTimeline(inset: 0, centered: true)
        }
        .frame(maxWidth: 360)
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
