import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// The selected moment, read top to bottom: what it was, then each thing in it.
struct ReadingColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    let highlightsItem: Bool
    let takeKeyboard: () -> Void
    @State private var expandedDuplicateGroups: Set<String> = []
    @State private var expandedBodyItems: Set<String> = []

    var body: some View {
        // ZStack + Color.clear ensures ReadingColumn always claims its remaining horizontal width
        // even when `model.selected == nil` (a bare `Group` with 0 children ignores `.frame`).
        ZStack(alignment: .topLeading) {
            Color.clear
            if let moment = model.selected {
                if isSnapshot {
                    page(moment).fixedSize(horizontal: false, vertical: true)
                } else {
                    ScrollView {
                        page(moment)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .id(moment.id)
                }
            }
        }
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
        .clipped()
        .onChange(of: model.selection) { _, _ in
            expandedDuplicateGroups.removeAll()
            expandedBodyItems.removeAll()
        }
        .onChange(of: model.itemSelection) { _, selectedID in
            guard let selectedID, let moment = model.selected else { return }
            for entry in ReadingEntry.grouped(moment.readingItems) {
                if entry.hiddenItems.contains(where: { $0.id == selectedID }) {
                    expandedDuplicateGroups.insert(entry.id)
                }
            }
        }
    }

    private func page(_ moment: Moment) -> some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        return VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 12) {
                IconStack(items: moment.leadItems, ring: palette.canvas.color, size: Metric.headerIcon)
                VStack(alignment: .leading, spacing: 8) {
                    Text(moment.title)
                        .font(.readingTitle)
                        .foregroundStyle(palette.ink.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                    HStack(spacing: 10) {
                        HStack(spacing: 5) {
                            Image(systemName: "clock")
                                .font(.metaIcon)
                                .accessibilityHidden(true)
                            Text("\(model.clock.day(moment.startedAt)) · \(model.clock.time(moment.startedAt))")
                                .font(.rowTime)
                        }
                        .foregroundStyle(palette.ink3.color)

                        if moment.isConversationThread {
                            Text("Thread")
                                .font(.badge)
                                .foregroundStyle(palette.ink3.color)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(palette.quietFill, in: .capsule)
                                .help("Ordered chronologically from oldest to newest")
                        }

                        Spacer(minLength: 8)

                        HStack(spacing: 6) {
                            QuietInlineActionButton(
                                title: "Copy link",
                                tooltip: "Copy fatfish:// link for CLI, MCP, or opening in fatfish (⇧⌘L)"
                            ) {
                                model.copyLink(for: moment)
                            } icon: {
                                Image(systemName: "link")
                                    .font(.metaIcon)
                                    .accessibilityHidden(true)
                            }

                            QuietInlineActionButton(
                                title: "Copy context",
                                tooltip: "Copy deduplicated, sanitized context for this moment"
                            ) {
                                Task { await model.copyAgentPrompt(for: moment) }
                            } icon: {
                                Image(systemName: "doc.on.doc")
                                    .font(.metaIcon)
                                    .accessibilityHidden(true)
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, Metric.rowInset)
            .padding(.bottom, 16)
            if isSnapshot {
                VStack(alignment: .leading, spacing: 6) {
                    itemList(moment)
                }
            } else {
                LazyVStack(alignment: .leading, spacing: 6) {
                    itemList(moment)
                }
            }
        }
        .padding(.horizontal, Metric.readingInset - Metric.rowInset)
        .padding(.top, 22)
        .padding(.bottom, Metric.readingInset)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func itemList(_ moment: Moment) -> some View {
        let isThread = moment.isConversationThread
        ForEach(ReadingEntry.grouped(moment.readingItems)) { entry in
            switch entry {
            case .item(let item, let nearDuplicates):
                VStack(alignment: .leading, spacing: 6) {
                    ItemEntry(
                        item: item,
                        highlighted: highlightsItem && item.id == model.itemSelection,
                        inConversationThread: isThread,
                        bodyExpanded: bodyExpandedBinding(for: item.id),
                        takeKeyboard: takeKeyboard
                    )
                    .onTapGesture {
                        model.itemSelection = item.id
                        takeKeyboard()
                    }

                    if !nearDuplicates.isEmpty {
                        NearDuplicateDisclosure(
                            duplicates: nearDuplicates,
                            expanded: expandedBinding(for: entry.id),
                            bodyExpanded: bodyExpandedBinding,
                            highlightsItem: highlightsItem,
                            indented: true,
                            takeKeyboard: takeKeyboard
                        )
                    }
                }

            case .detachedDuplicates(_, let duplicates):
                NearDuplicateDisclosure(
                    duplicates: duplicates,
                    expanded: expandedBinding(for: entry.id),
                    bodyExpanded: bodyExpandedBinding,
                    highlightsItem: highlightsItem,
                    indented: false,
                    takeKeyboard: takeKeyboard
                )
            }
        }
    }

    private func bodyExpandedBinding(for id: String) -> Binding<Bool> {
        Binding(
            get: { expandedBodyItems.contains(id) },
            set: { isExpanded in
                if isExpanded {
                    expandedBodyItems.insert(id)
                } else {
                    expandedBodyItems.remove(id)
                }
            }
        )
    }

    private func expandedBinding(for id: String) -> Binding<Bool> {
        Binding(
            get: { expandedDuplicateGroups.contains(id) },
            set: { isExpanded in
                if isExpanded {
                    expandedDuplicateGroups.insert(id)
                } else {
                    expandedDuplicateGroups.remove(id)
                }
            }
        )
    }
}

/// Groups a moment's items so visual near-duplicates (`nearDuplicateOf != nil`) collapse calmly
/// beneath their canonical item (or a quiet standalone disclosure pill when their target lives in
/// an earlier moment) without ever leaving a moment blank.
enum ReadingEntry: Identifiable {
    case item(MomentItem, nearDuplicates: [MomentItem])
    case detachedDuplicates(id: String, items: [MomentItem])

    var id: String {
        switch self {
        case .item(let item, _): item.id
        case .detachedDuplicates(let id, _): "dup-\(id)"
        }
    }

    var hiddenItems: [MomentItem] {
        switch self {
        case .item(_, let nearDuplicates): nearDuplicates
        case .detachedDuplicates(_, let items): items
        }
    }

    static func grouped(_ items: [MomentItem]) -> [ReadingEntry] {
        guard items.contains(where: { $0.nearDuplicateOf != nil }) else {
            return items.map { .item($0, nearDuplicates: []) }
        }
        let byID = Dictionary(items.map { ($0.id, $0) }) { first, _ in first }

        func inMomentAnchor(for item: MomentItem) -> MomentItem.ID? {
            var visited: Set<MomentItem.ID> = [item.id]
            var nextID = item.nearDuplicateOf
            var resolved: MomentItem.ID?
            while let target = nextID, let parent = byID[target], visited.insert(target).inserted {
                resolved = target
                nextID = parent.nearDuplicateOf
            }
            return resolved
        }

        // If every item in this moment is a near-duplicate without an in-moment non-duplicate root,
        // keep the newest item visible so selecting the moment never shows a blank reading column.
        let hasPrimary = items.contains { $0.nearDuplicateOf == nil }
        if !hasPrimary, let first = items.first {
            return [.item(first, nearDuplicates: Array(items.dropFirst()))]
        }

        var attached: [MomentItem.ID: [MomentItem]] = [:]
        var attachedIDs: Set<MomentItem.ID> = []
        var detachedByTarget: [String: [MomentItem]] = [:]

        for item in items where item.nearDuplicateOf != nil {
            if let anchor = inMomentAnchor(for: item),
                anchor != item.id,
                byID[anchor]?.nearDuplicateOf == nil
            {
                attached[anchor, default: []].append(item)
                attachedIDs.insert(item.id)
            } else if let target = item.nearDuplicateOf {
                let rootTarget = inMomentAnchor(for: item).flatMap { byID[$0]?.nearDuplicateOf } ?? target
                detachedByTarget[rootTarget, default: []].append(item)
            }
        }

        var emittedDetachedTargets: Set<String> = []
        var entries: [ReadingEntry] = []
        entries.reserveCapacity(items.count)

        for item in items {
            if attachedIDs.contains(item.id) { continue }
            if let target = item.nearDuplicateOf, detachedByTarget[target] != nil {
                if emittedDetachedTargets.insert(target).inserted, let group = detachedByTarget[target] {
                    entries.append(.detachedDuplicates(id: target, items: group))
                }
                continue
            }
            entries.append(.item(item, nearDuplicates: attached[item.id] ?? []))
        }
        return entries
    }
}

private struct NearDuplicateDisclosure: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var pillHovered = false

    let duplicates: [MomentItem]
    @Binding var expanded: Bool
    let bodyExpanded: (String) -> Binding<Bool>
    let highlightsItem: Bool
    let indented: Bool
    let takeKeyboard: () -> Void

    private var label: String {
        duplicates.count == 1 ? "1 similar capture" : "\(duplicates.count) similar captures"
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 6) {
            Button {
                withAnimation(reduceMotion ? Motion.reduced : Motion.quick) {
                    expanded.toggle()
                }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "square.on.square")
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text(label)
                        .font(.compactControl)
                    Image(systemName: "chevron.right")
                        .font(.badge)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                        .accessibilityHidden(true)
                }
                .foregroundStyle(pillHovered || expanded ? palette.ink.color : palette.ink2.color)
                .padding(.horizontal, 10)
                .frame(height: Metric.compactControlHeight)
                .background(pillHovered ? palette.selection.color : palette.quietFill, in: .capsule)
                .contentShape(.capsule)
            }
            .buttonStyle(.plain)
            .onHover { pillHovered = $0 }
            .accessibilityLabel(expanded ? "Hide \(label)" : "Show \(label)")
            .accessibilityValue(expanded ? "Expanded" : "Collapsed")

            if expanded {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(duplicates) { duplicate in
                        ItemEntry(
                            item: duplicate,
                            highlighted: highlightsItem && duplicate.id == model.itemSelection,
                            bodyExpanded: bodyExpanded(duplicate.id),
                            takeKeyboard: takeKeyboard
                        )
                        .onTapGesture {
                            model.itemSelection = duplicate.id
                            takeKeyboard()
                        }
                    }
                }
                .padding(6)
                .background(palette.surface.color, in: .rect(cornerRadius: Metric.groupRadius, style: .continuous))
                .transition(.opacity)
            }
        }
        .padding(.leading, indented ? Metric.entryIndent + Metric.rowInset : Metric.rowInset)
    }
}

private struct ItemEntry: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let item: MomentItem
    let highlighted: Bool
    var inConversationThread: Bool = false
    @Binding var bodyExpanded: Bool
    let takeKeyboard: () -> Void
    @State private var rowHovered = false
    @State private var iconHovered = false
    @State private var pictureHovered = false

    private func openLightbox() {
        model.itemSelection = item.id
        takeKeyboard()
        model.inspect(nil)
        model.openLightbox(for: item)
    }

    private func openFullPage() {
        model.itemSelection = item.id
        takeKeyboard()
        if item.hasImage && !model.media.missingPictures.contains(item.id) {
            model.inspect(nil)
            model.openLightbox(for: item)
        } else {
            model.closeLightbox()
            model.inspect(item)
        }
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let hasLiveImage = item.hasImage && !model.media.missingPictures.contains(item.id)
        let reply = item.agentReply
        let baseFill: Color = reply != nil ? palette.surface.color : .clear
        let fill = highlighted ? palette.selection.color : rowHovered ? palette.hoverFill : baseFill
        let cardSurface: CaptureMenuSurface = hasLiveImage ? .card : .text(inLightbox: false)
        let displayTitle = reply?.title ?? item.title
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: Metric.entryIndent - Metric.icon) {
                Button(action: openFullPage) {
                    ItemIcon(item: item)
                        .padding(2)
                        .background(
                            iconHovered ? palette.hoverFill : .clear,
                            in: .rect(cornerRadius: 6, style: .continuous)
                        )
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .onHover { iconHovered = $0 }
                .help(hasLiveImage ? "Open full view in lightbox (Space)" : "Open full view alongside sidebar (Space)")
                .accessibilityLabel("Open \(displayTitle) full view")
                .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 5.5 }

                Text(displayTitle)
                    .font(reply != nil ? .readingBody : .entryTitle)
                    .foregroundStyle(reply != nil ? palette.ink2.color : palette.ink.color)
                    .lineLimit(reply != nil ? 3 : 2)
                Spacer(minLength: 12)
                if let reply {
                    Text(reply.agentName)
                        .font(.badge)
                        .foregroundStyle(palette.ink3.color)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(palette.quietFill, in: .capsule)
                } else if inConversationThread && item.kind == .code {
                    Text("You")
                        .font(.badge)
                        .foregroundStyle(palette.ink2.color)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(palette.quietFill, in: .capsule)
                }
                Button(action: openFullPage) {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.metaIcon)
                        .foregroundStyle(rowHovered ? palette.ink.color : palette.ink3.color)
                        .frame(width: 20, height: 20)
                        .background(rowHovered ? palette.quietFill : .clear, in: .circle)
                }
                .buttonStyle(.plain)
                .opacity(rowHovered || highlighted ? 1 : 0)
                .help("Open full view (Space)")
                .accessibilityLabel("Open \(displayTitle) full view")
                Text(model.clock.time(item.capturedAt)).font(.rowTime).foregroundStyle(palette.ink3.color)
            }
            .contentShape(.rect)
            .onSecondaryClick { point in
                takeKeyboard()
                model.openCaptureMenu(item, surface: cardSurface, at: point)
            }
            // What the item holds sits under its title, clear of the icon column.
            VStack(alignment: .leading, spacing: 6) {
                if hasLiveImage {
                    pictureThumbnail(palette: palette)
                        .onSecondaryClick { point in
                            takeKeyboard()
                            model.openCaptureMenu(item, surface: .image(inLightbox: false), at: point)
                        }
                }
                if !item.body.isEmpty {
                    CollapsibleBodyText(
                        text: item.body,
                        isCode: item.kind == .code,
                        expanded: $bodyExpanded,
                        onSelect: {
                            model.itemSelection = item.id
                            takeKeyboard()
                        }
                    )
                    .onSecondaryClick { point in
                        takeKeyboard()
                        model.openCaptureMenu(item, surface: .text(inLightbox: false), at: point)
                    }
                }
                if let provenance = item.provenance {
                    HStack(spacing: 4) {
                        Image(systemName: item.kind == .appshot ? "macwindow" : "folder")
                            .font(.metaIcon)
                            .accessibilityHidden(true)
                        Text(provenance).font(.quiet)
                    }
                    .foregroundStyle(palette.ink3.color)
                    .contentShape(.rect)
                    .onSecondaryClick { point in
                        takeKeyboard()
                        model.openCaptureMenu(item, surface: cardSurface, at: point)
                    }
                }
            }
            .padding(.leading, Metric.entryIndent)
        }
        .padding(.horizontal, Metric.rowInset)
        .padding(.vertical, 10)
        .padding(.leading, reply != nil ? 10 : 0)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(fill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .contentShape(.rect)
        .onHover { rowHovered = $0 }
        .onSecondaryClick(placement: .background) { point in
            takeKeyboard()
            model.openCaptureMenu(item, surface: cardSurface, at: point)
        }
        .accessibilityAction(named: item.hasImage ? "Open in lightbox" : "Open large") {
            if item.hasImage {
                openLightbox()
            } else {
                model.inspect(item)
            }
        }
    }

    private func pictureThumbnail(palette: AppPalette) -> some View {
        let showExpand = pictureHovered || rowHovered
        return AppshotFrame(item: item, picture: model.pictures[item.id])
            .frame(maxWidth: Metric.pictureWidth, alignment: .leading)
            .padding(.vertical, 4)
            .task(id: item.id) { await model.ensurePicture(for: item) }
            .onHover { pictureHovered = $0 }
            .overlay(alignment: .topTrailing) {
                // Says the picture opens in the Lightbox; both the frame and affordance open it.
                Button(action: openLightbox) {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.badge)
                        .foregroundStyle(palette.ink.color)
                        .frame(width: 22, height: 22)
                        .background(palette.elevated.color.opacity(0.92), in: .circle)
                }
                .buttonStyle(.plain)
                .padding(8)
                .opacity(showExpand ? 1 : 0)
                .animation(reduceMotion ? nil : Motion.quick, value: showExpand)
                .help("Open in lightbox (Space)")
                .accessibilityHidden(true)
            }
            .onTapGesture(perform: openLightbox)
            .help("Open in lightbox (Space)")
            .accessibilityAddTraits(.isButton)
            .accessibilityLabel("Picture of \(item.title)")
            .accessibilityAction { openLightbox() }
    }
}

/// Renders short item bodies inline without clutter, and folds long/raw bodies behind a calm
/// semi-visible gradient fade that expands in place on click.
private struct CollapsibleBodyText: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let text: String
    let isCode: Bool
    @Binding var expanded: Bool
    let onSelect: () -> Void
    @State private var hovered = false

    private var collapsible: Bool {
        BodyCollapsePolicy.shouldCollapse(text)
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        if !collapsible {
            plainText(palette: palette)
        } else if expanded {
            VStack(alignment: .leading, spacing: 4) {
                plainText(palette: palette)
                Button {
                    withAnimation(reduceMotion ? Motion.reduced : Motion.quick) {
                        expanded = false
                    }
                    onSelect()
                } label: {
                    disclosureLabel("Show less", chevron: "chevron.up", palette: palette)
                }
                .buttonStyle(.plain)
                .onHover { hovered = $0 }
                .accessibilityLabel("Show less text")
                .accessibilityValue("Expanded")
            }
        } else {
            Button {
                withAnimation(reduceMotion ? Motion.reduced : Motion.quick) {
                    expanded = true
                }
                onSelect()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text(text)
                        .font(isCode ? .readingCode : .readingBody)
                        .lineSpacing(Metric.bodyLineSpacing)
                        .foregroundStyle(palette.ink2.color)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, maxHeight: isCode ? 72 : 76, alignment: .topLeading)
                        .clipped()
                        .opacity(hovered ? 0.96 : 0.78)
                        .mask {
                            LinearGradient(
                                stops: [
                                    .init(color: .black, location: 0.0),
                                    .init(color: .black.opacity(0.90), location: 0.34),
                                    .init(color: .black.opacity(0.36), location: 0.76),
                                    .init(color: .clear, location: 1.0),
                                ],
                                startPoint: .top,
                                endPoint: .bottom
                            )
                        }
                    disclosureLabel(BodyCollapsePolicy.showFullLabel(for: text), chevron: "chevron.down", palette: palette)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .onHover { hovered = $0 }
            .help("Click to show full text")
            .accessibilityLabel(BodyCollapsePolicy.showFullLabel(for: text))
            .accessibilityValue("Collapsed")
        }
    }

    private func plainText(palette: AppPalette) -> some View {
        Text(text)
            .font(isCode ? .readingCode : .readingBody)
            .lineSpacing(Metric.bodyLineSpacing)
            .foregroundStyle(palette.ink2.color)
            .fixedSize(horizontal: false, vertical: true)
            .modifier(SelectableText())
    }

    private func disclosureLabel(_ title: String, chevron: String, palette: AppPalette) -> some View {
        HStack(spacing: 4) {
            Text(title)
                .font(.quiet)
            Image(systemName: chevron)
                .font(.badge)
                .accessibilityHidden(true)
        }
        .foregroundStyle(hovered ? palette.ink.color : palette.ink3.color)
        .padding(.horizontal, 7)
        .frame(height: 20)
        .background(hovered ? palette.quietFill : .clear, in: .capsule)
        .padding(.leading, -7)
    }
}

/// A window's picture, framed. A made-up journal keeps none, so its windows are drawn instead.
/// Until a real picture is read, the frame holds a quiet sketch of a window.
struct AppshotFrame: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let item: MomentItem
    let picture: NSImage?

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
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
        .overlay { card.strokeBorder(palette.line.color, lineWidth: Metric.hairline(contrast: contrast)) }
        .compositingGroup()
        .shadow(color: .black.opacity(scheme == .dark ? 0.3 : 0.06), radius: 8, y: 3)
        .contentShape(.rect)
    }
}

/// Full-page detail view for one item alongside the live sidebar, with a Liquid Glass `(×)` close
/// button on the top-right. Esc, Space, switching moments in the sidebar, or the close button closes it.
struct InspectOverlay: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @AccessibilityFocusState private var titleFocused: Bool
    let item: MomentItem

    private var headerSubtitle: String {
        let when = "\(model.clock.day(item.capturedAt)) · \(model.clock.time(item.capturedAt))"
        if let provenance = item.provenance, !provenance.isEmpty {
            return "\(provenance) · \(when)"
        }
        return when
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let reply = item.agentReply
        let displayTitle = reply?.title ?? item.title

        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .top, spacing: 12) {
                    ItemIcon(item: item, size: Metric.headerIcon)
                        .padding(.top, 2)

                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 8) {
                            Text(displayTitle)
                                .font(.readingTitle)
                                .foregroundStyle(palette.ink.color)
                                .fixedSize(horizontal: false, vertical: true)
                                .accessibilityAddTraits(.isHeader)
                                .accessibilityFocused($titleFocused)
                            if let reply {
                                Text(reply.agentName)
                                    .font(.badge)
                                    .foregroundStyle(palette.ink3.color)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 3)
                                    .background(palette.quietFill, in: .capsule)
                            }
                        }
                        Text(headerSubtitle)
                            .font(.rowTime)
                            .foregroundStyle(palette.ink3.color)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)

                    LiquidGlassCircleButton(title: "Close", symbol: "xmark", shortcut: "Esc") {
                        model.inspect(nil)
                    }
                    .keyboardShortcut(.cancelAction)
                }

                HStack(spacing: 6) {
                    QuietInlineActionButton(
                        title: "Copy link",
                        tooltip: "Copy fatfish:// link for CLI, MCP, or opening in fatfish (⇧⌘L)"
                    ) {
                        model.copyLink(for: item)
                    } icon: {
                        Image(systemName: "link")
                            .font(.metaIcon)
                            .accessibilityHidden(true)
                    }

                    QuietInlineActionButton(
                        title: "Copy context",
                        tooltip: "Copy sanitized context brief for this capture"
                    ) {
                        Task { await model.copyAgentPrompt(for: item) }
                    } icon: {
                        Image(systemName: "doc.on.doc")
                            .font(.metaIcon)
                            .accessibilityHidden(true)
                    }
                }
            }
            .padding(.horizontal, Metric.readingInset)
            .padding(.top, 20)
            .padding(.bottom, 16)

            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if item.hasImage && !model.media.missingPictures.contains(item.id) {
                        AppshotFrame(item: item, picture: model.inspectedPicture ?? model.pictures[item.id])
                            .onSecondaryClick { point in
                                model.openCaptureMenu(item, surface: .image(inLightbox: false), at: point)
                            }
                    }
                    if let error = model.inspectedError {
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.circle")
                                .foregroundStyle(palette.ink2.color)
                                .accessibilityHidden(true)
                            Text(error)
                                .font(.control)
                                .foregroundStyle(palette.ink.color)
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 8)
                            Button("Retry") { model.inspect(item) }
                                .buttonStyle(PillButtonStyle(compact: true))
                        }
                        .padding(10)
                        .background(palette.quietFill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
                    }
                    let displayText = model.inspectedText ?? (item.body.isEmpty ? item.title : item.body)
                    Text(displayText)
                        .font(item.kind == .code ? .readingCode : .readingBody)
                        .lineSpacing(Metric.bodyLineSpacing)
                        .foregroundStyle(palette.ink2.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .textSelection(.enabled)
                        .onSecondaryClick { point in
                            model.openCaptureMenu(item, surface: .text(inLightbox: true), at: point)
                        }
                }
                .padding(.horizontal, Metric.readingInset)
                .padding(.bottom, Metric.readingInset)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(palette.canvas.color)
        // Esc still closes it once the text has taken the keyboard.
        .onExitCommand { model.inspect(nil) }
        .onAppear { titleFocused = true }
    }
}
