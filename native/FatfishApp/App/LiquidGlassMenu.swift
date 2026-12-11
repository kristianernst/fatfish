import AppKit
import FatfishCore
import SwiftUI

/// Pure geometry calculator for floating Liquid Glass menus and cascading submenus so panels never
/// clip outside the window bounds and submenus flip left when near the right window edge.
struct MenuPlacement: Equatable, Sendable {
    static let margin: CGFloat = 10

    let primaryOrigin: CGPoint
    let submenuOrigin: CGPoint?

    static func compute(
        anchor: CGPoint,
        containerSize: CGSize,
        primarySize: CGSize,
        submenuSize: CGSize?,
        submenuRowMidY: CGFloat?
    ) -> MenuPlacement {
        let maxX = max(margin, containerSize.width - primarySize.width - margin)
        let maxY = max(margin, containerSize.height - primarySize.height - margin)
        let px = min(max(anchor.x, margin), maxX)
        let py = min(max(anchor.y, margin), maxY)
        let primary = CGPoint(x: px.rounded(), y: py.rounded())

        guard let submenuSize else {
            return MenuPlacement(primaryOrigin: primary, submenuOrigin: nil)
        }

        let gap = Metric.menuSubmenuGap
        let rightCandidate = primary.x + primarySize.width + gap
        let leftCandidate = primary.x - submenuSize.width - gap
        let sx: CGFloat
        if rightCandidate + submenuSize.width + margin <= containerSize.width {
            sx = rightCandidate
        } else if leftCandidate >= margin {
            sx = leftCandidate
        } else {
            sx = max(margin, containerSize.width - submenuSize.width - margin)
        }

        // Align the first selectable row (~44 pt below submenu top when searchable, else 4 pt) with the parent trigger row.
        let triggerOffsetY = submenuRowMidY ?? 0
        let idealY = primary.y + triggerOffsetY - 46
        let maxSubY = max(margin, containerSize.height - submenuSize.height - margin)
        let sy = min(max(idealY, margin), maxSubY)
        return MenuPlacement(primaryOrigin: primary, submenuOrigin: CGPoint(x: sx.rounded(), y: sy.rounded()))
    }
}

/// Captures right-clicks and Control+clicks cleanly without intercepting left-clicks, drags,
/// hover states, scroll events, or native text selection.
private struct SecondaryClickOverlay: NSViewRepresentable {
    let onSecondaryClick: (CGPoint) -> Void

    func makeNSView(context: Context) -> SecondaryClickCatcherView {
        SecondaryClickCatcherView(onSecondaryClick: onSecondaryClick)
    }

    func updateNSView(_ nsView: SecondaryClickCatcherView, context: Context) {
        nsView.onSecondaryClick = onSecondaryClick
    }
}

@MainActor
private final class SecondaryClickCatcherView: NSView {
    var onSecondaryClick: (CGPoint) -> Void

    init(onSecondaryClick: @escaping (CGPoint) -> Void) {
        self.onSecondaryClick = onSecondaryClick
        super.init(frame: .zero)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) is unavailable")
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard let superview else { return nil }
        let local = convert(point, from: superview)
        guard bounds.contains(local) else { return nil }
        guard let event = NSApp.currentEvent else { return nil }
        let isSecondary =
            event.type == .rightMouseDown
            || (event.type == .leftMouseDown && event.modifierFlags.contains(.control))
        return isSecondary ? self : nil
    }

    override func rightMouseDown(with event: NSEvent) {
        fire(for: event)
    }

    override func mouseDown(with event: NSEvent) {
        if event.modifierFlags.contains(.control) {
            fire(for: event)
        } else {
            super.mouseDown(with: event)
        }
    }

    private func fire(for event: NSEvent) {
        guard let contentView = window?.contentView else { return }
        let pt = contentView.convert(event.locationInWindow, from: nil)
        let flippedY = contentView.isFlipped ? pt.y : (contentView.bounds.height - pt.y)
        let yInSafeArea = flippedY - contentView.safeAreaInsets.top
        onSecondaryClick(CGPoint(x: pt.x, y: yInSafeArea))
    }
}

extension View {
    /// Attaches a first-class Liquid Glass secondary-click (right-click / Control+click) handler
    /// with zero interference on left-click, hover, scroll, or text selection.
    func onSecondaryClick(
        enabled: Bool = true,
        perform action: @escaping (CGPoint) -> Void
    ) -> some View {
        modifier(SecondaryClickModifier(enabled: enabled, action: action))
    }
}

private struct SecondaryClickModifier: ViewModifier {
    @Environment(\.isSnapshot) private var isSnapshot
    let enabled: Bool
    let action: (CGPoint) -> Void

    func body(content: Content) -> some View {
        if enabled && !isSnapshot {
            content.overlay {
                SecondaryClickOverlay(onSecondaryClick: action)
            }
        } else {
            content
        }
    }
}

// MARK: - Active Context Menu Overlay

/// Renders the active Liquid Glass context menu, cascading searchable submenu, or toolbar
/// Sources dropdown over the timeline window, with full keyboard navigation and outside-click dismissal.
struct LiquidGlassMenuHost: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        if let active = model.activeMenu {
            GeometryReader { proxy in
                ZStack(alignment: .topLeading) {
                    Color.clear
                        .contentShape(.rect)
                        .onTapGesture { model.dismissMenu() }
                        .onSecondaryClick { _ in model.dismissMenu() }
                        .accessibilityHidden(true)

                    switch active.target {
                    case .moment(let moment):
                        MomentContextMenu(
                            moment: moment,
                            anchor: active.anchor,
                            containerSize: proxy.size
                        )
                    case .capture(let item, let inLightbox):
                        CaptureContextMenu(
                            item: item,
                            inLightbox: inLightbox,
                            anchor: active.anchor,
                            containerSize: proxy.size
                        )
                    case .sourcesDropdown:
                        SourcesDropdownPanel()
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                            .padding(.top, 8)
                            .padding(.trailing, 14)
                    }
                }
                .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
                .onExitCommand { model.dismissMenu() }
                .onKeyPress(.escape) {
                    model.dismissMenu()
                    return .handled
                }
            }
            .transition(reduceMotion ? .opacity : .opacity.combined(with: .scale(scale: 0.97, anchor: .topLeading)))
            .animation(reduceMotion ? Motion.reduced : Motion.quick, value: model.activeMenu?.id)
        }
    }
}

// MARK: - Shared Menu Primitives

enum MenuRowIcon {
    case symbol(String)
    case agentMark
    case appGlyph(SupportedAppGlyph)
    case appIdentity(name: String, bundleID: String?, fallback: SupportedAppGlyph?)
}

private struct GlassMenuPanel<Content: View>: View {
    @Environment(\.colorScheme) private var scheme
    let width: CGFloat
    var style: GlassStyle = .menu
    @ViewBuilder let content: Content

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        let isSubmenu = style == .submenu
        VStack(alignment: .leading, spacing: 1) {
            content
        }
        .padding(Metric.menuPadding)
        .frame(width: width, alignment: .leading)
        .glassSurface(in: shape, interactive: true, style: style)
        .shadow(
            color: .black.opacity(scheme == .dark ? (isSubmenu ? 0.50 : 0.40) : (isSubmenu ? 0.16 : 0.12)),
            radius: isSubmenu ? 22 : 16,
            y: isSubmenu ? 10 : 8
        )
        .shadow(
            color: .black.opacity(scheme == .dark ? 0.28 : 0.06),
            radius: 2,
            y: 1
        )
    }
}

private struct MenuLeadingIcon: View {
    @Environment(AppModel.self) private var model
    let icon: MenuRowIcon
    let color: Color

    var body: some View {
        Group {
            switch icon {
            case .symbol(let name):
                Image(systemName: name)
                    .font(.rowIcon)
                    .foregroundStyle(color)
            case .agentMark:
                AgentCompanionMark(side: Metric.icon)
                    .foregroundStyle(color)
            case .appGlyph(let glyph):
                AppGlyphView(glyph: glyph, side: Metric.icon)
                    .foregroundStyle(color)
            case .appIdentity(let name, let bundleID, let fallback):
                if let live = model.icons[name] {
                    Image(nsImage: live)
                        .resizable()
                        .interpolation(.high)
                        .frame(width: Metric.icon, height: Metric.icon)
                } else if let glyph = fallback ?? SupportedApps.glyph(forAppName: name, bundleID: bundleID) {
                    AppGlyphView(glyph: glyph, side: Metric.icon)
                        .foregroundStyle(color)
                } else {
                    Image(systemName: "macwindow")
                        .font(.rowIcon)
                        .foregroundStyle(color)
                }
            }
        }
        .frame(width: Metric.icon, height: Metric.icon, alignment: .center)
        .accessibilityHidden(true)
    }
}

private struct LiquidGlassMenuRow: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let title: String
    let icon: MenuRowIcon
    var shortcut: String? = nil
    var hasSubmenu = false
    var isSelected = false
    var isChecked = false
    var isDanger = false
    var subtitle: String? = nil
    var onHoverChange: ((Bool) -> Void)? = nil
    let action: () -> Void

    @State private var hovered = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let active = isSelected || hovered
        let fill: Color = {
            if isDanger {
                return active ? palette.danger.color.opacity(scheme == .dark ? 0.18 : 0.09) : .clear
            }
            if isSelected { return palette.selection.color.opacity(scheme == .dark ? 0.90 : 0.86) }
            if hovered { return palette.hoverFill }
            return .clear
        }()
        let textColor: Color = isDanger ? palette.danger.color : palette.ink.color
        let iconColor: Color = {
            if isDanger { return palette.danger.color }
            return active ? palette.ink.color : palette.icon.color
        }()

        Button(action: action) {
            HStack(spacing: 9) {
                MenuLeadingIcon(icon: icon, color: iconColor)
                HStack(spacing: 5) {
                    Text(title)
                        .font(isSelected ? .menuItemStrong : .menuItem)
                        .foregroundStyle(textColor)
                        .lineLimit(1)
                    if let subtitle, !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.quiet)
                            .foregroundStyle(palette.ink3.color)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if isChecked {
                    Image(systemName: "checkmark")
                        .font(.badge)
                        .foregroundStyle(palette.ink.color)
                        .accessibilityHidden(true)
                } else if let shortcut, !shortcut.isEmpty {
                    Text(shortcut)
                        .font(.menuShortcut)
                        .foregroundStyle(isDanger ? palette.danger.color.opacity(0.78) : palette.ink3.color)
                        .lineLimit(1)
                }
                if hasSubmenu {
                    Image(systemName: "chevron.right")
                        .font(.badge)
                        .foregroundStyle(active ? palette.ink2.color : palette.ink3.color)
                        .frame(width: 10, alignment: .trailing)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 8)
            .frame(height: Metric.menuRowHeight)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(fill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .onHover { inside in
            hovered = inside
            onHoverChange?(inside)
        }
        .accessibilityAddTraits(isChecked ? .isSelected : [])
    }
}

/// Multi-select checkbox row with a reserved leading checkbox gutter so app icons never jump on hover.
private struct LiquidGlassCheckRow: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let title: String
    let icon: MenuRowIcon
    var category: String? = nil
    let checked: Bool
    var highlighted = false
    let action: () -> Void

    @State private var hovered = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let active = highlighted || hovered
        let fill: Color = highlighted
            ? palette.selection.color.opacity(scheme == .dark ? 0.90 : 0.86)
            : hovered ? palette.hoverFill : .clear

        Button(action: action) {
            HStack(spacing: 8) {
                ZStack {
                    if checked {
                        RoundedRectangle(cornerRadius: 4, style: .continuous)
                            .fill(palette.control.color)
                            .frame(width: 14, height: 14)
                        Image(systemName: "checkmark")
                            .font(.badge)
                            .foregroundStyle(palette.onControl.color)
                    } else if active {
                        RoundedRectangle(cornerRadius: 4, style: .continuous)
                            .fill(palette.quietFill)
                            .frame(width: 14, height: 14)
                    }
                }
                .frame(width: 16, height: 16)
                .accessibilityHidden(true)

                MenuLeadingIcon(icon: icon, color: active ? palette.ink.color : palette.icon.color)

                Text(title)
                    .font(checked ? .menuItemStrong : .menuItem)
                    .foregroundStyle(palette.ink.color)
                    .lineLimit(1)

                if let category, !category.isEmpty {
                    Text(category)
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                        .lineLimit(1)
                }

                Spacer(minLength: 4)
            }
            .padding(.horizontal, 8)
            .frame(height: Metric.menuRowHeight)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(fill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .accessibilityAddTraits(checked ? .isSelected : [])
        .accessibilityValue(checked ? "Selected" : "Not selected")
    }
}

private struct MenuSearchHeader: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let placeholder: String
    @Binding var text: String
    @FocusState.Binding var focused: Bool

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        HStack(spacing: 7) {
            Image(systemName: "magnifyingglass")
                .font(.metaIcon)
                .foregroundStyle(palette.ink3.color)
                .accessibilityHidden(true)
            TextField(placeholder, text: $text)
                .textFieldStyle(.plain)
                .font(.menuItem)
                .foregroundStyle(palette.ink.color)
                .focused($focused)
            if !text.isEmpty {
                Button {
                    text = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.metaIcon)
                        .foregroundStyle(palette.ink3.color)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear filter")
            }
        }
        .padding(.horizontal, 10)
        .frame(height: Metric.menuSearchHeight)
        .background(palette.quietFill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .padding(.bottom, 4)
    }
}

private struct MenuGroupGap: View {
    var body: some View {
        Color.clear.frame(height: 6).accessibilityHidden(true)
    }
}

// MARK: - Moment Right-Click Context Menu

private struct MomentContextMenu: View {
    enum Submenu: Equatable {
        case filterByApp
        case searchScope
        case captureSources
        case sendToAgent
    }

    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let moment: Moment
    let anchor: CGPoint
    let containerSize: CGSize

    @State private var openSubmenu: Submenu? = nil
    @State private var submenuHoverTask: Task<Void, Never>?
    @State private var appSearch = ""
    @State private var agentTargets: [AppModel.InstalledAgentTarget] = []
    @FocusState private var searchFocused: Bool

    private var leadPictureItem: MomentItem? {
        moment.items.first { $0.hasImage && !model.media.missingPictures.contains($0.id) }
    }

    private var leadItem: MomentItem? {
        moment.items.first
    }

    private var sourceAppTarget: (item: MomentItem, url: URL)? {
        for item in moment.items {
            if let url = model.resolvableAppURL(for: item) {
                return (item, url)
            }
        }
        return nil
    }

    private var estimatedPrimaryHeight: CGFloat {
        var rows = 11
        if leadPictureItem != nil { rows += 1 }
        if sourceAppTarget != nil { rows += 1 }
        return CGFloat(rows) * (Metric.menuRowHeight + 1) + 3 * 6 + Metric.menuPadding * 2 + 8
    }

    private var estimatedSubmenuSize: CGSize? {
        guard let openSubmenu else { return nil }
        switch openSubmenu {
        case .filterByApp:
            let options = AppFilterOption.filtered(model.availableAppFilterOptions, by: appSearch)
            let groupCount = max(1, AppFilterOption.grouped(options).count)
            let h = min(380, Metric.menuSearchHeight + 16 + CGFloat(max(options.count, 1)) * 31 + CGFloat(groupCount) * 22 + 24)
            return CGSize(width: Metric.submenuWidth, height: h)
        case .searchScope:
            let h = CGFloat(SearchScope.allCases.count) * 31 + 16
            return CGSize(width: 196, height: h)
        case .captureSources:
            let h = CGFloat(Feeder.allCases.count) * 32 + 48
            return CGSize(width: 248, height: h)
        case .sendToAgent:
            let agentRows = min(agentTargets.count, 7)
            let copyRows = leadPictureItem != nil ? 3 : 2
            let h = CGFloat(agentRows + copyRows) * 31 + (agentRows > 0 ? 34 : 0) + 28
            return CGSize(width: Metric.submenuWidth, height: min(360, h))
        }
    }

    private var submenuTriggerMidY: CGFloat? {
        switch openSubmenu {
        case .filterByApp:
            return Metric.menuPadding + Metric.menuRowHeight * 1.5
        case .searchScope:
            return Metric.menuPadding + Metric.menuRowHeight * 2.5
        case .captureSources:
            return Metric.menuPadding + Metric.menuRowHeight * 3.5
        case .sendToAgent:
            let rowsBefore = 7 + (leadPictureItem != nil ? 1 : 0) + (sourceAppTarget != nil ? 1 : 0)
            return Metric.menuPadding + CGFloat(rowsBefore) * (Metric.menuRowHeight + 1) + 12
        case nil:
            return nil
        }
    }

    var body: some View {
        let placement = MenuPlacement.compute(
            anchor: anchor,
            containerSize: containerSize,
            primarySize: CGSize(width: Metric.menuWidth, height: estimatedPrimaryHeight),
            submenuSize: estimatedSubmenuSize,
            submenuRowMidY: submenuTriggerMidY
        )

        GlassEffectContainer(spacing: Metric.menuSubmenuGap) {
            ZStack(alignment: .topLeading) {
                primaryPanel
                    .offset(x: placement.primaryOrigin.x, y: placement.primaryOrigin.y)

                if let openSubmenu, let subOrigin = placement.submenuOrigin {
                    submenuPanel(openSubmenu)
                        .offset(x: subOrigin.x, y: subOrigin.y)
                        .transition(.opacity)
                }
            }
        }
        .onAppear {
            agentTargets = model.availableAgentTargets()
        }
        .onDisappear {
            submenuHoverTask?.cancel()
            submenuHoverTask = nil
        }
    }

    private var primaryPanel: some View {
        GlassMenuPanel(width: Metric.menuWidth, style: .menu) {
            if let pictured = leadPictureItem {
                LiquidGlassMenuRow(
                    title: "Open in lightbox",
                    icon: .symbol("viewfinder"),
                    shortcut: "Space",
                    onHoverChange: { if $0 { scheduleSubmenu(nil) } }
                ) {
                    model.dismissMenu()
                    model.selection = moment.id
                    model.itemSelection = pictured.id
                    model.inspect(nil)
                    model.openLightbox(for: pictured)
                }
            } else if let lead = leadItem {
                LiquidGlassMenuRow(
                    title: "Inspect text",
                    icon: .symbol("doc.text.magnifyingglass"),
                    shortcut: "Space",
                    onHoverChange: { if $0 { scheduleSubmenu(nil) } }
                ) {
                    model.dismissMenu()
                    model.selection = moment.id
                    model.inspect(lead)
                }
            }

            LiquidGlassMenuRow(
                title: "Filter by app",
                icon: .symbol("square.grid.2x2"),
                shortcut: "F",
                hasSubmenu: true,
                isSelected: openSubmenu == .filterByApp,
                onHoverChange: { if $0 { scheduleSubmenu(.filterByApp) } }
            ) {
                openSubmenu = openSubmenu == .filterByApp ? nil : .filterByApp
                if openSubmenu == .filterByApp { searchFocused = true }
            }

            LiquidGlassMenuRow(
                title: "Search scope",
                icon: .symbol("square.3.layers.3d"),
                shortcut: "S",
                hasSubmenu: true,
                isSelected: openSubmenu == .searchScope,
                onHoverChange: { if $0 { scheduleSubmenu(.searchScope) } }
            ) {
                openSubmenu = openSubmenu == .searchScope ? nil : .searchScope
            }

            LiquidGlassMenuRow(
                title: "Capture source",
                icon: .symbol("tray.full"),
                hasSubmenu: true,
                isSelected: openSubmenu == .captureSources,
                onHoverChange: { if $0 { scheduleSubmenu(.captureSources) } }
            ) {
                openSubmenu = openSubmenu == .captureSources ? nil : .captureSources
            }

            MenuGroupGap()

            if let pictured = leadPictureItem {
                LiquidGlassMenuRow(
                    title: "Copy screenshot",
                    icon: .symbol("photo.on.rectangle"),
                    shortcut: "⇧⌘C",
                    onHoverChange: { if $0 { scheduleSubmenu(nil) } }
                ) {
                    model.dismissMenu()
                    Task { await model.copyScreenshot(of: pictured) }
                }
            }

            LiquidGlassMenuRow(
                title: "Copy text",
                icon: .symbol("doc.on.doc"),
                shortcut: "⌘C",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.copyText(of: moment) }
            }

            LiquidGlassMenuRow(
                title: "Copy as Markdown",
                icon: .symbol("doc.richtext"),
                shortcut: "⌥⌘C",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.copyMarkdown(of: moment) }
            }

            if let target = sourceAppTarget {
                LiquidGlassMenuRow(
                    title: "Open \(target.item.app.name)",
                    icon: .appIdentity(
                        name: target.item.app.name,
                        bundleID: target.item.app.bundleID,
                        fallback: target.item.resolvedGlyph
                    ),
                    onHoverChange: { if $0 { scheduleSubmenu(nil) } }
                ) {
                    model.dismissMenu()
                    model.openResolvedApp(at: target.url, name: target.item.app.name)
                }
            }

            LiquidGlassMenuRow(
                title: "Send to agent",
                icon: .agentMark,
                shortcut: "⇧A",
                hasSubmenu: true,
                isSelected: openSubmenu == .sendToAgent,
                onHoverChange: { if $0 { scheduleSubmenu(.sendToAgent) } }
            ) {
                openSubmenu = openSubmenu == .sendToAgent ? nil : .sendToAgent
            }

            MenuGroupGap()

            LiquidGlassMenuRow(
                title: "New note",
                icon: .symbol("square.and.pencil"),
                shortcut: "⌘N",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                model.sheet = .note
            }

            LiquidGlassMenuRow(
                title: "Explain this moment",
                icon: .symbol("text.bubble"),
                shortcut: model.onboardShortcut.displayLabel,
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.explainMoment(moment) }
            }

            MenuGroupGap()

            LiquidGlassMenuRow(
                title: "Forget moment…",
                icon: .symbol("trash"),
                shortcut: "⌘⌫",
                isDanger: true,
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                model.requestForget(.moment(moment))
            }
        }
    }

    @ViewBuilder
    private func submenuPanel(_ submenu: Submenu) -> some View {
        switch submenu {
        case .filterByApp:
            AppFilterSubmenuPanel(
                search: $appSearch,
                searchFocused: $searchFocused
            )
        case .searchScope:
            GlassMenuPanel(width: 196, style: .submenu) {
                ForEach(SearchScope.allCases) { scope in
                    LiquidGlassMenuRow(
                        title: scope.label,
                        icon: .symbol(scopeSymbol(scope)),
                        isSelected: model.scope == scope,
                        isChecked: model.scope == scope
                    ) {
                        model.scope = scope
                        model.dismissMenu()
                    }
                }
            }
        case .captureSources:
            GlassMenuPanel(width: 248, style: .submenu) {
                ForEach(Feeder.allCases, id: \.self) { feeder in
                    let status = model.source(feeder)
                    SourceQuickToggleRow(source: status)
                }
            }
        case .sendToAgent:
            SendToAgentSubmenuPanel(
                targets: agentTargets,
                screenshotItem: leadPictureItem,
                onSelectTarget: { destination in
                    model.dismissMenu()
                    Task { await model.sendToAgent(moment: moment, destination: destination) }
                },
                onCopyPrompt: {
                    model.dismissMenu()
                    Task { await model.copyAgentPrompt(for: moment) }
                },
                onCopyRecallCommand: {
                    model.dismissMenu()
                    model.copyCLIRecallCommand(for: moment)
                }
            )
        }
    }

    private func scheduleSubmenu(_ next: Submenu?) {
        submenuHoverTask?.cancel()
        if next == openSubmenu { return }
        submenuHoverTask = Task {
            try? await Task.sleep(for: .milliseconds(65))
            guard !Task.isCancelled else { return }
            openSubmenu = next
        }
    }

    private func scopeSymbol(_ scope: SearchScope) -> String {
        switch scope {
        case .all: "tray.2"
        case .appshots: "macwindow"
        case .notes: "note.text"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .pictures: "photo"
        }
    }
}

// MARK: - Capture / Screenshot Right-Click Context Menu

private struct CaptureContextMenu: View {
    @Environment(AppModel.self) private var model
    let item: MomentItem
    let inLightbox: Bool
    let anchor: CGPoint
    let containerSize: CGSize

    @State private var showSendToAgent = false
    @State private var hoverTask: Task<Void, Never>?
    @State private var agentTargets: [AppModel.InstalledAgentTarget] = []

    private var hasLiveImage: Bool {
        item.hasImage && !model.media.missingPictures.contains(item.id)
    }

    private var appURL: URL? {
        model.resolvableAppURL(for: item)
    }

    private var estimatedHeight: CGFloat {
        var rows = 8
        if hasLiveImage { rows += inLightbox ? 3 : 4 }
        if appURL != nil { rows += 1 }
        return CGFloat(rows) * (Metric.menuRowHeight + 1) + 3 * 6 + Metric.menuPadding * 2 + 8
    }

    private var sendSubmenuSize: CGSize? {
        guard showSendToAgent else { return nil }
        let agentRows = min(agentTargets.count, 7)
        let copyRows = hasLiveImage ? 3 : 2
        let h = CGFloat(agentRows + copyRows) * 31 + (agentRows > 0 ? 34 : 0) + 28
        return CGSize(width: Metric.submenuWidth, height: min(360, h))
    }

    private var sendRowMidY: CGFloat {
        var rowsBefore = 4
        if hasLiveImage { rowsBefore += inLightbox ? 3 : 4 }
        if !inLightbox { rowsBefore += 1 }
        return Metric.menuPadding + CGFloat(rowsBefore) * (Metric.menuRowHeight + 1) + 12
    }

    var body: some View {
        let primaryWidth = Metric.menuWidth + 12
        let placement = MenuPlacement.compute(
            anchor: anchor,
            containerSize: containerSize,
            primarySize: CGSize(width: primaryWidth, height: estimatedHeight),
            submenuSize: sendSubmenuSize,
            submenuRowMidY: showSendToAgent ? sendRowMidY : nil
        )

        GlassEffectContainer(spacing: Metric.menuSubmenuGap) {
            ZStack(alignment: .topLeading) {
                GlassMenuPanel(width: primaryWidth, style: .menu) {
                    if hasLiveImage {
                        LiquidGlassMenuRow(
                            title: "Copy screenshot",
                            icon: .symbol("photo.on.rectangle"),
                            shortcut: "⇧⌘C",
                            onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                        ) {
                            model.dismissMenu()
                            Task { await model.copyScreenshot(of: item) }
                        }

                        LiquidGlassMenuRow(
                            title: "Save screenshot as…",
                            icon: .symbol("square.and.arrow.down"),
                            shortcut: "⌘S",
                            onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                        ) {
                            model.dismissMenu()
                            Task { await model.saveScreenshotAs(of: item) }
                        }

                        if !inLightbox {
                            LiquidGlassMenuRow(
                                title: "Open in lightbox",
                                icon: .symbol("viewfinder"),
                                shortcut: "Space",
                                onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                            ) {
                                model.dismissMenu()
                                model.itemSelection = item.id
                                model.inspect(nil)
                                model.openLightbox(for: item)
                            }
                        }

                        MenuGroupGap()
                    }

                    if !inLightbox {
                        LiquidGlassMenuRow(
                            title: "Inspect full text",
                            icon: .symbol("doc.text.magnifyingglass"),
                            shortcut: "I",
                            onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                        ) {
                            model.dismissMenu()
                            model.itemSelection = item.id
                            model.inspect(item)
                        }
                    }

                    LiquidGlassMenuRow(
                        title: "Copy text",
                        icon: .symbol("doc.on.doc"),
                        shortcut: "⌘C",
                        onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                    ) {
                        model.dismissMenu()
                        Task { await model.copyText(of: item) }
                    }

                    if hasLiveImage {
                        LiquidGlassMenuRow(
                            title: "Copy visible screen text",
                            icon: .symbol("text.viewfinder"),
                            onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                        ) {
                            model.dismissMenu()
                            Task { await model.copyVisibleScreenText(of: item) }
                        }
                    }

                    LiquidGlassMenuRow(
                        title: "Copy as Markdown",
                        icon: .symbol("doc.richtext"),
                        shortcut: "⌥⌘C",
                        onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                    ) {
                        model.dismissMenu()
                        Task { await model.copyMarkdown(of: item) }
                    }

                    LiquidGlassMenuRow(
                        title: "Copy item ID",
                        icon: .symbol("number"),
                        onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                    ) {
                        model.dismissMenu()
                        model.copyItemID(item)
                    }

                    MenuGroupGap()

                    LiquidGlassMenuRow(
                        title: "Send to agent",
                        icon: .agentMark,
                        shortcut: "⇧A",
                        hasSubmenu: true,
                        isSelected: showSendToAgent,
                        onHoverChange: { if $0 { scheduleSendSubmenu(true) } }
                    ) {
                        showSendToAgent.toggle()
                    }

                    let isAppFiltered = model.selectedAppFilters.contains(item.appFilterKey)
                    LiquidGlassMenuRow(
                        title: isAppFiltered ? "Show all apps" : "Filter by \(item.appFilterDisplayName)",
                        icon: .appIdentity(
                            name: item.appFilterDisplayName,
                            bundleID: item.app.bundleID,
                            fallback: item.resolvedGlyph
                        ),
                        isChecked: isAppFiltered,
                        onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                    ) {
                        model.dismissMenu()
                        if inLightbox { model.closeLightbox() }
                        model.toggleAppFilter(item.appFilterKey, displayName: item.appFilterDisplayName)
                    }

                    if let url = appURL {
                        LiquidGlassMenuRow(
                            title: "Open \(item.app.name)",
                            icon: .symbol("arrow.up.forward.app"),
                            onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                        ) {
                            model.dismissMenu()
                            model.openResolvedApp(at: url, name: item.app.name)
                        }
                    }

                    MenuGroupGap()

                    LiquidGlassMenuRow(
                        title: "Forget capture…",
                        icon: .symbol("trash"),
                        shortcut: "⌘⌫",
                        isDanger: true,
                        onHoverChange: { if $0 { scheduleSendSubmenu(false) } }
                    ) {
                        model.dismissMenu()
                        model.requestForget(.item(item))
                    }
                }
                .offset(x: placement.primaryOrigin.x, y: placement.primaryOrigin.y)

                if showSendToAgent, let subOrigin = placement.submenuOrigin {
                    SendToAgentSubmenuPanel(
                        targets: agentTargets,
                        screenshotItem: hasLiveImage ? item : nil,
                        onSelectTarget: { destination in
                            model.dismissMenu()
                            Task { await model.sendToAgent(item: item, destination: destination) }
                        },
                        onCopyPrompt: {
                            model.dismissMenu()
                            Task { await model.copyAgentPrompt(for: item) }
                        },
                        onCopyRecallCommand: {
                            model.dismissMenu()
                            model.copyCLIRecallCommand(for: item)
                        }
                    )
                    .offset(x: subOrigin.x, y: subOrigin.y)
                    .transition(.opacity)
                }
            }
        }
        .onAppear {
            agentTargets = model.availableAgentTargets()
        }
        .onDisappear {
            hoverTask?.cancel()
            hoverTask = nil
        }
    }

    private func scheduleSendSubmenu(_ open: Bool) {
        hoverTask?.cancel()
        if open == showSendToAgent { return }
        hoverTask = Task {
            try? await Task.sleep(for: .milliseconds(65))
            guard !Task.isCancelled else { return }
            showSendToAgent = open
        }
    }
}

/// Cascading Liquid Glass submenu for handing a moment or capture to a coding agent.
private struct SendToAgentSubmenuPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let targets: [AppModel.InstalledAgentTarget]
    let screenshotItem: MomentItem?
    let onSelectTarget: (AppModel.InstalledAgentTarget) -> Void
    let onCopyPrompt: () -> Void
    let onCopyRecallCommand: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        GlassMenuPanel(width: Metric.submenuWidth, style: .submenu) {
            if !targets.isEmpty {
                SectionLabel(text: "Open & paste in", inset: 8)
                    .padding(.top, 2)
                    .padding(.bottom, 2)
                ScrollView {
                    VStack(alignment: .leading, spacing: 1) {
                        ForEach(targets) { target in
                            AgentTargetRow(target: target, liveColor: palette.live) {
                                onSelectTarget(target)
                            }
                        }
                    }
                }
                .frame(maxHeight: 224)
                .scrollIndicators(.automatic)

                MenuGroupGap()
            }

            LiquidGlassMenuRow(
                title: "Copy agent prompt",
                icon: .agentMark
            ) {
                onCopyPrompt()
            }

            if let screenshotItem {
                LiquidGlassMenuRow(
                    title: "Copy screenshot",
                    icon: .symbol("photo.on.rectangle")
                ) {
                    model.dismissMenu()
                    Task { await model.copyScreenshot(of: screenshotItem) }
                }
            }

            LiquidGlassMenuRow(
                title: "Copy recall command",
                icon: .symbol("terminal")
            ) {
                onCopyRecallCommand()
            }
        }
    }
}

private struct AgentTargetRow: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let target: AppModel.InstalledAgentTarget
    let liveColor: RGB
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        Button(action: action) {
            HStack(spacing: 9) {
                MenuLeadingIcon(
                    icon: .appIdentity(
                        name: target.destination.name,
                        bundleID: target.destination.bundleIDs.first,
                        fallback: target.destination.glyph
                    ),
                    color: hovered ? palette.ink.color : palette.icon.color
                )
                Text(target.destination.name)
                    .font(.menuItem)
                    .foregroundStyle(palette.ink.color)
                    .lineLimit(1)
                Text(target.destination.category)
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .lineLimit(1)
                Spacer(minLength: 6)
                if target.isRunning {
                    StatusDot(color: liveColor)
                }
            }
            .padding(.horizontal, 8)
            .frame(height: Metric.menuRowHeight)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(hovered ? palette.hoverFill : .clear, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .help("Copy context brief and open \(target.destination.name)")
    }
}

// MARK: - Searchable App Filter Submenu

private struct AppFilterSubmenuPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Binding var search: String
    @FocusState.Binding var searchFocused: Bool

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let filtered = AppFilterOption.filtered(model.availableAppFilterOptions, by: search)
        let grouped = AppFilterOption.grouped(filtered)

        GlassMenuPanel(width: Metric.submenuWidth, style: .submenu) {
            MenuSearchHeader(placeholder: "Filter apps & sources…", text: $search, focused: $searchFocused)

            if grouped.isEmpty {
                Text("No matching apps")
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(Array(grouped.enumerated()), id: \.element.group) { idx, entry in
                            if idx > 0 { MenuGroupGap() }
                            SectionLabel(text: entry.group.rawValue, inset: 8)
                                .padding(.top, idx == 0 ? 2 : 0)
                                .padding(.bottom, 2)
                            ForEach(entry.options) { option in
                                LiquidGlassCheckRow(
                                    title: option.name,
                                    icon: .appIdentity(
                                        name: option.name,
                                        bundleID: option.bundleID,
                                        fallback: option.glyph
                                    ),
                                    category: option.category,
                                    checked: model.selectedAppFilters.contains(option.id)
                                ) {
                                    model.toggleAppFilter(option.id, displayName: option.name)
                                }
                            }
                        }
                    }
                }
                .frame(maxHeight: 290)
                .scrollIndicators(.automatic)
            }

            if !model.selectedAppFilters.isEmpty {
                MenuGroupGap()
                LiquidGlassMenuRow(
                    title: "Clear app filter",
                    icon: .symbol("xmark.circle")
                ) {
                    model.clearAppFilters()
                    model.dismissMenu()
                }
            }
        }
    }
}

// MARK: - Toolbar Sources Dropdown (Application Piece)

struct SourcesToolbarTrigger: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false

    private var liveCount: Int {
        Feeder.allCases.filter { model.source($0).isOn }.count
    }

    private var isOpen: Bool {
        model.activeMenu?.target == .sourcesDropdown
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let dotColor: RGB? = {
            if model.needsPermissionAttention { return palette.attention }
            if liveCount > 0 { return palette.live }
            return nil
        }()
        let fill: Color = isOpen
            ? palette.selection.color
            : hovered ? palette.hoverFill : .clear

        Button {
            if isOpen {
                model.dismissMenu()
            } else {
                model.openSourcesDropdown()
            }
        } label: {
            HStack(spacing: 6) {
                if let dotColor {
                    StatusDot(color: dotColor)
                } else {
                    Image(systemName: "square.stack.3d.up")
                        .font(.metaIcon)
                        .foregroundStyle(palette.icon.color)
                        .accessibilityHidden(true)
                }
                Text(liveCount > 0 ? "Sources · \(liveCount) live" : "Sources")
                    .font(.compactControl)
                    .foregroundStyle(palette.ink.color)
                    .lineLimit(1)
                Image(systemName: "chevron.down")
                    .font(.badge)
                    .foregroundStyle(palette.ink3.color)
                    .rotationEffect(.degrees(isOpen ? 180 : 0))
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 9)
            .frame(height: Metric.compactControlHeight + 2)
            .background(fill, in: .capsule)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .help("Capture sources and quick actions")
        .accessibilityLabel(liveCount > 0 ? "Sources, \(liveCount) live" : "Sources")
    }
}

struct SourcesDropdownPanel: View {
    private static let workspaceFeeders: [Feeder] = [.git, .note, .window, .shell]

    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var filterText = ""
    @FocusState private var searchFocused: Bool

    private var agentFeeders: [Feeder] {
        Feeder.allCases.filter { !Self.workspaceFeeders.contains($0) }
    }

    private func matches(_ feeder: Feeder) -> Bool {
        let q = filterText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return true }
        return feeder.label.lowercased().contains(q) || feeder.summary.lowercased().contains(q)
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let workspace = Self.workspaceFeeders.filter(matches)
        let agents = agentFeeders.filter(matches)

        GlassMenuPanel(width: Metric.sourcesDropdownWidth, style: .menu) {
            MenuSearchHeader(placeholder: "Filter sources…", text: $filterText, focused: $searchFocused)

            if workspace.isEmpty && agents.isEmpty {
                Text("No matching sources")
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
            } else {
                if !workspace.isEmpty {
                    SectionLabel(text: "Workspace", inset: 8)
                        .padding(.top, 2)
                        .padding(.bottom, 2)
                    ForEach(workspace, id: \.self) { feeder in
                        SourceQuickToggleRow(source: model.source(feeder))
                    }
                }
                if !agents.isEmpty {
                    if !workspace.isEmpty { MenuGroupGap() }
                    SectionLabel(text: "Coding agents", inset: 8)
                        .padding(.top, workspace.isEmpty ? 2 : 0)
                        .padding(.bottom, 2)
                    ForEach(agents, id: \.self) { feeder in
                        SourceQuickToggleRow(source: model.source(feeder))
                    }
                }
            }

            MenuGroupGap()

            LiquidGlassMenuRow(
                title: "Capture front window",
                icon: .symbol("viewfinder"),
                shortcut: model.captureShortcut.displayLabel
            ) {
                model.dismissMenu()
                Task { await model.capture() }
            }

            LiquidGlassMenuRow(
                title: "Explain a task…",
                icon: .symbol("text.bubble"),
                shortcut: model.onboardShortcut.displayLabel
            ) {
                model.dismissMenu()
                Task { await model.explainTask() }
            }

            LiquidGlassMenuRow(
                title: "Source settings…",
                icon: .symbol("slider.horizontal.3"),
                shortcut: "⌘,"
            ) {
                model.dismissMenu()
                model.openSettings(.sources)
            }
        }
    }
}

private struct SourceQuickToggleRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let source: SourceStatus
    @State private var hovered = false

    private var statusColor: RGB? {
        let palette = AppPalette.of(scheme, contrast: contrast)
        switch source.state {
        case .live, .idle, .enabled: return palette.live
        case .paused, .failed: return palette.attention
        case .off: return nil
        }
    }

    private var statusText: String {
        switch source.state {
        case .paused: "Paused"
        case .failed: "Stopped"
        case .off: "Off"
        case .live, .idle, .enabled: source.lastActiveAt.map(model.clock.ago) ?? "On"
        }
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        HStack(spacing: 9) {
            AppGlyphView(glyph: SupportedApps.glyph(for: source.feeder), side: Metric.icon)
                .foregroundStyle(hovered ? palette.ink.color : palette.icon.color)
                .accessibilityHidden(true)
            Text(source.feeder.label)
                .font(.menuItemStrong)
                .foregroundStyle(palette.ink.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            HStack(spacing: 5) {
                if let statusColor {
                    StatusDot(color: statusColor)
                }
                Text(statusText)
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .monospacedDigit()
                    .lineLimit(1)
            }
            Toggle(source.feeder.label, isOn: Binding(
                get: { source.isOn },
                set: { on in Task { await model.setSource(source.feeder, on: on) } }
            ))
            .toggleStyle(SwitchToggleStyle())
        }
        .padding(.horizontal, 8)
        .frame(height: Metric.menuRowHeight + 2)
        .background(hovered ? palette.hoverFill : .clear, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .contentShape(.rect)
        .onHover { hovered = $0 }
    }
}

// MARK: - Quiet Confirmation Toast Pill

struct QuietToastBanner: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let message: String

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        HStack(spacing: 7) {
            Image(systemName: "checkmark.circle.fill")
                .font(.metaIcon)
                .foregroundStyle(palette.live.color)
                .accessibilityHidden(true)
            Text(message)
                .font(.compactControl)
                .foregroundStyle(palette.ink.color)
                .lineLimit(1)
        }
        .padding(.horizontal, 12)
        .frame(height: Metric.compactControlHeight + 4)
        .glassSurface(in: .capsule, style: .menu)
        .shadow(color: .black.opacity(scheme == .dark ? 0.36 : 0.12), radius: 14, y: 6)
        .allowsHitTesting(false)
        .accessibilityElement(children: .combine)
    }
}
