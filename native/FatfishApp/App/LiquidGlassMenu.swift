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
        submenuRowMidY: CGFloat?,
        submenuHeaderOffset: CGFloat = 18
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

        // Align the first selectable row in the submenu cleanly with the parent trigger row.
        let triggerOffsetY = submenuRowMidY ?? 0
        let idealY = primary.y + triggerOffsetY - submenuHeaderOffset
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
        onSecondaryClick(MenuAnchor.point(for: event, window: window) ?? .zero)
    }
}

/// Converts AppKit window-space pointer events into the safe-area top-left coordinate space
/// shared by `LiquidGlassMenuHost`.
@MainActor
enum MenuAnchor {
    static func point(for event: NSEvent, window: NSWindow?) -> CGPoint? {
        guard let contentView = (window ?? event.window ?? NSApp.keyWindow)?.contentView else { return nil }
        let pt = contentView.convert(event.locationInWindow, from: nil)
        let flippedY = contentView.isFlipped ? pt.y : (contentView.bounds.height - pt.y)
        let yInSafeArea = flippedY - contentView.safeAreaInsets.top
        return CGPoint(x: pt.x, y: yInSafeArea)
    }

    static func currentPointer(fallback: CGPoint = CGPoint(x: 420, y: 120)) -> CGPoint {
        if let event = NSApp.currentEvent, let pt = point(for: event, window: event.window) {
            return CGPoint(x: pt.x, y: pt.y + 10)
        }
        return fallback
    }
}

enum SecondaryClickPlacement {
    case overlay
    case background
}

extension View {
    /// Attaches a first-class Liquid Glass secondary-click (right-click / Control+click) handler
    /// with zero interference on left-click, hover, scroll, or text selection.
    func onSecondaryClick(
        enabled: Bool = true,
        placement: SecondaryClickPlacement = .overlay,
        perform action: @escaping (CGPoint) -> Void
    ) -> some View {
        modifier(SecondaryClickModifier(enabled: enabled, placement: placement, action: action))
    }
}

private struct SecondaryClickModifier: ViewModifier {
    @Environment(\.isSnapshot) private var isSnapshot
    let enabled: Bool
    let placement: SecondaryClickPlacement
    let action: (CGPoint) -> Void

    func body(content: Content) -> some View {
        if enabled && !isSnapshot {
            switch placement {
            case .overlay:
                content.overlay {
                    SecondaryClickOverlay(onSecondaryClick: action)
                }
            case .background:
                content.background {
                    SecondaryClickOverlay(onSecondaryClick: action)
                }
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
                    case .capture(let item, let surface):
                        CaptureContextMenu(
                            item: item,
                            surface: surface,
                            anchor: active.anchor,
                            containerSize: proxy.size
                        )
                    case .sendToAgent(let subject):
                        SendToAgentPopoverMenu(
                            subject: subject,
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
        case copy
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
        var rows = 9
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
        case .copy:
            let rows = (leadPictureItem != nil ? 2 : 0) + 3
            let h = CGFloat(rows) * 31 + 18
            return CGSize(width: 224, height: h)
        case .sendToAgent:
            let agentRows = min(agentTargets.count, 7)
            let copyRows = leadPictureItem != nil ? 3 : 2
            let h = CGFloat(agentRows + copyRows) * 31 + (agentRows > 0 ? 34 : 0) + 28
            return CGSize(width: Metric.submenuWidth, height: min(360, h))
        }
    }

    private var submenuHeaderOffset: CGFloat {
        switch openSubmenu {
        case .filterByApp: 46
        case .sendToAgent: agentTargets.isEmpty ? 18 : 30
        default: 18
        }
    }

    private var submenuTriggerMidY: CGFloat? {
        let step = Metric.menuRowHeight + 1
        switch openSubmenu {
        case .filterByApp:
            return Metric.menuPadding + step * 1.5
        case .searchScope:
            return Metric.menuPadding + step * 2.5
        case .captureSources:
            return Metric.menuPadding + step * 3.5
        case .copy:
            return Metric.menuPadding + step * 4.5 + 6
        case .sendToAgent:
            let rowsBefore: CGFloat = 5 + (sourceAppTarget != nil ? 1 : 0)
            return Metric.menuPadding + step * (rowsBefore + 0.5) + 6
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
            submenuRowMidY: submenuTriggerMidY,
            submenuHeaderOffset: submenuHeaderOffset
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

            LiquidGlassMenuRow(
                title: "Copy",
                icon: .symbol("doc.on.doc"),
                hasSubmenu: true,
                isSelected: openSubmenu == .copy,
                onHoverChange: { if $0 { scheduleSubmenu(.copy) } }
            ) {
                openSubmenu = openSubmenu == .copy ? nil : .copy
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
        case .copy:
            GlassMenuPanel(width: 224, style: .submenu) {
                if let pictured = leadPictureItem {
                    LiquidGlassMenuRow(
                        title: "Copy image",
                        icon: .symbol("photo.on.rectangle"),
                        shortcut: "⇧⌘C"
                    ) {
                        model.dismissMenu()
                        Task { await model.copyScreenshot(of: pictured) }
                    }

                    LiquidGlassMenuRow(
                        title: "Save image as…",
                        icon: .symbol("square.and.arrow.down"),
                        shortcut: "⌘S"
                    ) {
                        model.dismissMenu()
                        Task { await model.saveScreenshotAs(of: pictured) }
                    }

                    MenuGroupGap()
                }

                LiquidGlassMenuRow(
                    title: "Copy text",
                    icon: .symbol("doc.on.doc"),
                    shortcut: "⌘C"
                ) {
                    model.dismissMenu()
                    Task { await model.copyText(of: moment) }
                }

                LiquidGlassMenuRow(
                    title: "Copy as Markdown",
                    icon: .symbol("doc.richtext"),
                    shortcut: "⌥⌘C"
                ) {
                    model.dismissMenu()
                    Task { await model.copyMarkdown(of: moment) }
                }

                LiquidGlassMenuRow(
                    title: "Copy recall command",
                    icon: .symbol("terminal")
                ) {
                    model.dismissMenu()
                    model.copyCLIRecallCommand(for: moment)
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

// MARK: - Surface-Aware Capture Context Menu

private struct CaptureContextMenu: View {
    enum Submenu: Equatable {
        case copy
        case sendToAgent
    }

    @Environment(AppModel.self) private var model
    let item: MomentItem
    let surface: CaptureMenuSurface
    let anchor: CGPoint
    let containerSize: CGSize

    @State private var openSubmenu: Submenu? = nil
    @State private var hoverTask: Task<Void, Never>?
    @State private var agentTargets: [AppModel.InstalledAgentTarget] = []

    private var hasLiveImage: Bool {
        item.hasImage && !model.media.missingPictures.contains(item.id)
    }

    private var hasVisibleScreenText: Bool {
        model.hasVisibleScreenText(for: item)
    }

    private var appURL: URL? {
        model.resolvableAppURL(for: item)
    }

    private var canToggleAutoCaptureExclusion: Bool {
        item.kind == .appshot
            && model.autoCaptureEnabled
            && !item.app.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var groups: [[CaptureMenuAction]] {
        CaptureMenuPlan.groups(
            for: surface,
            hasLiveImage: hasLiveImage,
            hasVisibleScreenText: hasVisibleScreenText,
            canOpenApp: appURL != nil,
            canToggleAutoCaptureExclusion: canToggleAutoCaptureExclusion
        )
    }

    private var estimatedHeight: CGFloat {
        let rows = groups.reduce(0) { $0 + $1.count }
        let gaps = max(0, groups.count - 1)
        return CGFloat(rows) * (Metric.menuRowHeight + 1) + CGFloat(gaps) * 6 + Metric.menuPadding * 2 + 6
    }

    private var submenuSize: CGSize? {
        guard let openSubmenu else { return nil }
        switch openSubmenu {
        case .copy:
            let rows = (hasLiveImage ? 2 : 0) + (hasLiveImage && hasVisibleScreenText ? 1 : 0) + 3
            let gaps = hasLiveImage ? 1 : 0
            let h = CGFloat(rows) * 31 + CGFloat(gaps) * 6 + 18
            return CGSize(width: 224, height: h)
        case .sendToAgent:
            let agentRows = min(agentTargets.count, 7)
            let copyRows = hasLiveImage ? 3 : 2
            let h = CGFloat(agentRows + copyRows) * 31 + (agentRows > 0 ? 34 : 0) + 28
            return CGSize(width: Metric.submenuWidth, height: min(360, h))
        }
    }

    private var submenuHeaderOffset: CGFloat {
        switch openSubmenu {
        case .sendToAgent: agentTargets.isEmpty ? 18 : 30
        default: 18
        }
    }

    private func triggerMidY(for target: CaptureMenuAction) -> CGFloat? {
        let step = Metric.menuRowHeight + 1
        var y = Metric.menuPadding
        for (groupIdx, group) in groups.enumerated() {
            if groupIdx > 0 { y += 6 }
            for action in group {
                if action == target {
                    return y + Metric.menuRowHeight * 0.5
                }
                y += step
            }
        }
        return nil
    }

    private var activeSubmenuRowMidY: CGFloat? {
        switch openSubmenu {
        case .copy: triggerMidY(for: .copySubmenu)
        case .sendToAgent: triggerMidY(for: .sendToAgent)
        case nil: nil
        }
    }

    var body: some View {
        let primaryWidth = Metric.menuWidth + 12
        let placement = MenuPlacement.compute(
            anchor: anchor,
            containerSize: containerSize,
            primarySize: CGSize(width: primaryWidth, height: estimatedHeight),
            submenuSize: submenuSize,
            submenuRowMidY: activeSubmenuRowMidY,
            submenuHeaderOffset: submenuHeaderOffset
        )

        GlassEffectContainer(spacing: Metric.menuSubmenuGap) {
            ZStack(alignment: .topLeading) {
                GlassMenuPanel(width: primaryWidth, style: .menu) {
                    ForEach(Array(groups.enumerated()), id: \.offset) { groupIdx, group in
                        if groupIdx > 0 {
                            MenuGroupGap()
                        }
                        ForEach(group, id: \.self) { action in
                            rowView(for: action)
                        }
                    }
                }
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
            hoverTask?.cancel()
            hoverTask = nil
        }
    }

    @ViewBuilder
    private func rowView(for action: CaptureMenuAction) -> some View {
        switch action {
        case .copyImage:
            LiquidGlassMenuRow(
                title: "Copy image",
                icon: .symbol("photo.on.rectangle"),
                shortcut: "⇧⌘C",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.copyScreenshot(of: item) }
            }

        case .saveImageAs:
            LiquidGlassMenuRow(
                title: "Save image as…",
                icon: .symbol("square.and.arrow.down"),
                shortcut: "⌘S",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.saveScreenshotAs(of: item) }
            }

        case .copyTextFromImage:
            let primaryCopyShortcut: String? =
                if case .text(_, let screenTextOnly) = surface, screenTextOnly { "⌘C" } else { nil }
            LiquidGlassMenuRow(
                title: "Copy text from image",
                icon: .symbol("text.viewfinder"),
                shortcut: primaryCopyShortcut,
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.copyVisibleScreenText(of: item) }
            }

        case .openInLightbox:
            LiquidGlassMenuRow(
                title: "Open in lightbox",
                icon: .symbol("viewfinder"),
                shortcut: surface == .similarHit ? nil : "Space",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                if surface != .similarHit {
                    model.itemSelection = item.id
                    model.inspect(nil)
                }
                model.openLightbox(for: item)
            }

        case .inspectFullText:
            LiquidGlassMenuRow(
                title: "Inspect full text",
                icon: .symbol("doc.text.magnifyingglass"),
                shortcut: "I",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                model.itemSelection = item.id
                model.inspect(item)
            }

        case .copyText:
            LiquidGlassMenuRow(
                title: "Copy text",
                icon: .symbol("doc.on.doc"),
                shortcut: "⌘C",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.copyText(of: item) }
            }

        case .copyAllText:
            LiquidGlassMenuRow(
                title: "Copy all text",
                icon: .symbol("doc.on.doc"),
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.copyText(of: item) }
            }

        case .copyMarkdown:
            LiquidGlassMenuRow(
                title: "Copy as Markdown",
                icon: .symbol("doc.richtext"),
                shortcut: "⌥⌘C",
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                Task { await model.copyMarkdown(of: item) }
            }

        case .copyItemID:
            LiquidGlassMenuRow(
                title: "Copy item ID",
                icon: .symbol("number"),
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                model.copyItemID(item)
            }

        case .copySubmenu:
            LiquidGlassMenuRow(
                title: "Copy",
                icon: .symbol("doc.on.doc"),
                hasSubmenu: true,
                isSelected: openSubmenu == .copy,
                onHoverChange: { if $0 { scheduleSubmenu(.copy) } }
            ) {
                openSubmenu = openSubmenu == .copy ? nil : .copy
            }

        case .sendToAgent:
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

        case .filterByApp:
            let isAppFiltered = model.selectedAppFilters.contains(item.appFilterKey)
            LiquidGlassMenuRow(
                title: isAppFiltered ? "Show all apps" : "Filter by \(item.appFilterDisplayName)",
                icon: .appIdentity(
                    name: item.appFilterDisplayName,
                    bundleID: item.app.bundleID,
                    fallback: item.resolvedGlyph
                ),
                isChecked: isAppFiltered,
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                if surface.isInLightbox { model.closeLightbox() }
                model.toggleAppFilter(item.appFilterKey, displayName: item.appFilterDisplayName)
            }

        case .openApp:
            if let url = appURL {
                LiquidGlassMenuRow(
                    title: "Open \(item.app.name)",
                    icon: .symbol("arrow.up.forward.app"),
                    onHoverChange: { if $0 { scheduleSubmenu(nil) } }
                ) {
                    model.dismissMenu()
                    model.openResolvedApp(at: url, name: item.app.name)
                }
            }

        case .toggleAutoCaptureExclusion:
            let excluded = model.isAppExcludedFromAutoCapture(item.app.name)
            LiquidGlassMenuRow(
                title: excluded ? "Allow \(item.app.name) in auto-capture" : "Exclude \(item.app.name) from auto-capture",
                icon: .symbol(excluded ? "eye" : "eye.slash"),
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                model.toggleAutoCaptureExclusion(appName: item.app.name)
            }

        case .forgetCapture:
            LiquidGlassMenuRow(
                title: "Forget capture…",
                icon: .symbol("trash"),
                shortcut: "⌘⌫",
                isDanger: true,
                onHoverChange: { if $0 { scheduleSubmenu(nil) } }
            ) {
                model.dismissMenu()
                model.requestForget(.item(item))
            }
        }
    }

    @ViewBuilder
    private func submenuPanel(_ submenu: Submenu) -> some View {
        switch submenu {
        case .copy:
            GlassMenuPanel(width: 224, style: .submenu) {
                if hasLiveImage {
                    LiquidGlassMenuRow(
                        title: "Copy image",
                        icon: .symbol("photo.on.rectangle"),
                        shortcut: "⇧⌘C"
                    ) {
                        model.dismissMenu()
                        Task { await model.copyScreenshot(of: item) }
                    }

                    LiquidGlassMenuRow(
                        title: "Save image as…",
                        icon: .symbol("square.and.arrow.down"),
                        shortcut: "⌘S"
                    ) {
                        model.dismissMenu()
                        Task { await model.saveScreenshotAs(of: item) }
                    }

                    MenuGroupGap()
                }

                LiquidGlassMenuRow(
                    title: "Copy text",
                    icon: .symbol("doc.on.doc"),
                    shortcut: "⌘C"
                ) {
                    model.dismissMenu()
                    Task { await model.copyText(of: item) }
                }

                if hasLiveImage && hasVisibleScreenText {
                    LiquidGlassMenuRow(
                        title: "Copy text from image",
                        icon: .symbol("text.viewfinder")
                    ) {
                        model.dismissMenu()
                        Task { await model.copyVisibleScreenText(of: item) }
                    }
                }

                LiquidGlassMenuRow(
                    title: "Copy as Markdown",
                    icon: .symbol("doc.richtext"),
                    shortcut: "⌥⌘C"
                ) {
                    model.dismissMenu()
                    Task { await model.copyMarkdown(of: item) }
                }

                LiquidGlassMenuRow(
                    title: "Copy item ID",
                    icon: .symbol("number")
                ) {
                    model.dismissMenu()
                    model.copyItemID(item)
                }
            }

        case .sendToAgent:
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
        }
    }

    private func scheduleSubmenu(_ next: Submenu?) {
        hoverTask?.cancel()
        if next == openSubmenu { return }
        hoverTask = Task {
            try? await Task.sleep(for: .milliseconds(65))
            guard !Task.isCancelled else { return }
            openSubmenu = next
        }
    }
}

/// Standalone Liquid Glass `Send to agent` menu opened from one-click moment/detail header actions.
private struct SendToAgentPopoverMenu: View {
    @Environment(AppModel.self) private var model
    let subject: AppModel.SendToAgentSubject
    let anchor: CGPoint
    let containerSize: CGSize
    @State private var agentTargets: [AppModel.InstalledAgentTarget] = []

    private var screenshotItem: MomentItem? {
        switch subject {
        case .moment(let moment):
            moment.items.first { $0.hasImage && !model.media.missingPictures.contains($0.id) }
        case .moments(let moments):
            moments.lazy.flatMap(\.items).first { $0.hasImage && !model.media.missingPictures.contains($0.id) }
        case .item(let item):
            (item.hasImage && !model.media.missingPictures.contains(item.id)) ? item : nil
        case .brief:
            nil
        }
    }

    private var supportsRecallCommand: Bool {
        if case .brief = subject { return false }
        return true
    }

    private var estimatedHeight: CGFloat {
        let agentRows = min(agentTargets.count, 7)
        let copyRows = (screenshotItem != nil ? 2 : 1) + (supportsRecallCommand ? 1 : 0)
        return min(360, CGFloat(agentRows + copyRows) * 31 + (agentRows > 0 ? 34 : 0) + 28)
    }

    var body: some View {
        let placement = MenuPlacement.compute(
            anchor: anchor,
            containerSize: containerSize,
            primarySize: CGSize(width: Metric.submenuWidth, height: estimatedHeight),
            submenuSize: nil,
            submenuRowMidY: nil
        )
        SendToAgentSubmenuPanel(
            targets: agentTargets,
            screenshotItem: screenshotItem,
            onSelectTarget: { destination in
                model.dismissMenu()
                switch subject {
                case .moment(let moment):
                    Task { await model.sendToAgent(moment: moment, destination: destination) }
                case .moments(let moments):
                    Task { await model.sendToAgent(moments: moments, destination: destination) }
                case .item(let item):
                    Task { await model.sendToAgent(item: item, destination: destination) }
                case .brief(let title, let markdown):
                    model.sendToAgent(briefTitle: title, markdown: markdown, destination: destination)
                }
            },
            onCopyPrompt: {
                model.dismissMenu()
                switch subject {
                case .moment(let moment):
                    Task { await model.copyAgentPrompt(for: moment) }
                case .moments(let moments):
                    Task { await model.copyAgentPrompt(for: moments) }
                case .item(let item):
                    Task { await model.copyAgentPrompt(for: item) }
                case .brief(let title, let markdown):
                    model.copyTaskBrief(title: title, markdown: markdown)
                }
            },
            onCopyRecallCommand: supportsRecallCommand ? {
                model.dismissMenu()
                switch subject {
                case .moment(let moment):
                    model.copyCLIRecallCommand(for: moment)
                case .moments(let moments):
                    model.copyCLIRecallCommand(for: moments)
                case .item(let item):
                    model.copyCLIRecallCommand(for: item)
                case .brief:
                    break
                }
            } : nil
        )
        .offset(x: placement.primaryOrigin.x, y: placement.primaryOrigin.y)
        .onAppear {
            agentTargets = model.availableAgentTargets()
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
    let onCopyRecallCommand: (() -> Void)?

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
                    title: "Copy image",
                    icon: .symbol("photo.on.rectangle")
                ) {
                    model.dismissMenu()
                    Task { await model.copyScreenshot(of: screenshotItem) }
                }
            }

            if let onCopyRecallCommand {
                LiquidGlassMenuRow(
                    title: "Copy recall command",
                    icon: .symbol("terminal")
                ) {
                    onCopyRecallCommand()
                }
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

    private var liveCount: Int {
        Feeder.allCases.filter { model.source($0).isOn }.count
    }

    private var isOpen: Bool {
        model.activeMenu?.target == .sourcesDropdown
    }

    private var badge: ToolbarIconButton.BadgeTone? {
        if model.needsPermissionAttention { return .attention }
        if liveCount > 0 { return .live }
        return nil
    }

    private var tooltip: String {
        if model.needsPermissionAttention { return "Sources · permission needed" }
        if liveCount > 0 { return "Sources · \(liveCount) live" }
        return "Capture sources"
    }

    var body: some View {
        ToolbarIconButton(
            title: tooltip,
            symbol: "square.stack.3d.up",
            badge: badge,
            isActive: isOpen
        ) {
            if isOpen {
                model.dismissMenu()
            } else {
                model.openSourcesDropdown()
            }
        }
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
                        if feeder == .window {
                            AutoCaptureQuickToggleRow(windowSource: model.source(.window))
                            if model.source(.window).isOn && model.autoCaptureEnabled {
                                AutoCapturePauseQuickRow()
                            }
                        }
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

private struct AutoCaptureQuickToggleRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let windowSource: SourceStatus
    @State private var hovered = false

    var body: some View {
        @Bindable var model = model
        let palette = AppPalette.of(scheme, contrast: contrast)
        let active = windowSource.isOn && model.autoCaptureEnabled
        let paused = active && model.isAutoCapturePaused
        HStack(spacing: 9) {
            Image(systemName: "sparkles.rectangle.stack")
                .font(.metaIcon)
                .foregroundStyle(active ? palette.ink.color : palette.ink3.color)
                .frame(width: Metric.icon, height: Metric.icon)
                .accessibilityHidden(true)
            Text("Auto-capture")
                .font(.menuItem)
                .foregroundStyle(palette.ink2.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            HStack(spacing: 5) {
                if active {
                    StatusDot(color: paused ? palette.attention : palette.live)
                }
                Text(paused ? "Paused" : active ? "On" : "Off")
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .lineLimit(1)
            }
            Toggle("Auto-capture active windows", isOn: $model.autoCaptureEnabled)
                .toggleStyle(SwitchToggleStyle())
        }
        .padding(.leading, 22)
        .padding(.trailing, 8)
        .frame(height: Metric.menuRowHeight)
        .background(hovered ? palette.hoverFill : .clear, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .contentShape(.rect)
        .onHover { hovered = $0 }
        .disabled(!windowSource.isOn)
        .opacity(windowSource.isOn ? 1 : 0.45)
        .help("Quietly capture active windows on app switch or pause")
    }
}

private struct AutoCapturePauseQuickRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let paused = model.isAutoCapturePaused
        let label: String = {
            if paused, let mins = model.autoCapturePauseRemainingMinutes {
                return "Resume auto-capture (\(mins)m left)"
            }
            return paused ? "Resume auto-capture" : "Pause auto-capture (30m)"
        }()
        Button {
            if paused {
                model.resumeAutoCapture()
            } else {
                model.pauseAutoCapture(minutes: 30)
            }
            model.dismissMenu()
        } label: {
            HStack(spacing: 9) {
                Image(systemName: paused ? "play.circle" : "pause.circle")
                    .font(.metaIcon)
                    .foregroundStyle(hovered ? palette.ink.color : palette.ink3.color)
                    .frame(width: Metric.icon, height: Metric.icon)
                    .accessibilityHidden(true)
                Text(label)
                    .font(.quiet)
                    .foregroundStyle(hovered ? palette.ink.color : palette.ink2.color)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.leading, 22)
            .padding(.trailing, 8)
            .frame(height: Metric.menuRowHeight - 2)
            .background(hovered ? palette.hoverFill : .clear, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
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
