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
    }

    private func page(_ moment: Moment) -> some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        return VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 12) {
                IconStack(items: moment.leadItems, ring: palette.canvas.color, size: Metric.headerIcon)
                VStack(alignment: .leading, spacing: 5) {
                    Text(moment.title)
                        .font(.readingTitle)
                        .foregroundStyle(palette.ink.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                    HStack(spacing: 5) {
                        Image(systemName: "clock")
                            .font(.metaIcon)
                            .accessibilityHidden(true)
                        Text("\(model.clock.day(moment.startedAt)) · \(model.clock.time(moment.startedAt))")
                            .font(.rowTime)
                    }
                    .foregroundStyle(palette.ink3.color)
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
        ForEach(moment.items) { item in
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
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let item: MomentItem
    let highlighted: Bool
    @State private var rowHovered = false
    @State private var pictureHovered = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let fill = highlighted ? palette.selection.color : rowHovered ? palette.hoverFill : .clear
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: Metric.entryIndent - Metric.icon) {
                ItemIcon(item: item).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 3.5 }
                Text(item.title).font(.entryTitle).foregroundStyle(palette.ink.color).lineLimit(2)
                Spacer(minLength: 12)
                Text(model.clock.time(item.capturedAt)).font(.rowTime).foregroundStyle(palette.ink3.color)
            }
            // What the item holds sits under its title, clear of the icon column.
            VStack(alignment: .leading, spacing: 6) {
                if item.hasImage && !model.media.missingPictures.contains(item.id) {
                    AppshotFrame(item: item, picture: model.pictures[item.id])
                        .frame(maxWidth: Metric.pictureWidth, alignment: .leading)
                        .padding(.vertical, 4)
                        .task(id: item.id) { await model.ensurePicture(for: item) }
                        .onHover { pictureHovered = $0 }
                        .overlay(alignment: .topTrailing) {
                            // Says the picture opens large; the frame itself is the button.
                            Image(systemName: "arrow.up.left.and.arrow.down.right")
                                .font(.badge)
                                .foregroundStyle(palette.ink.color)
                                .frame(width: 22, height: 22)
                                .background(palette.elevated.color.opacity(0.92), in: .circle)
                                .padding(8)
                                .opacity(pictureHovered ? 1 : 0)
                                .animation(reduceMotion ? nil : Motion.quick, value: pictureHovered)
                                .allowsHitTesting(false)
                                .accessibilityHidden(true)
                        }
                        .onTapGesture { model.inspect(item) }
                        .help("Open large (Space)")
                        .accessibilityAddTraits(.isButton)
                        .accessibilityLabel("Picture of \(item.title)")
                        .accessibilityAction { model.inspect(item) }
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
                    HStack(spacing: 4) {
                        Image(systemName: item.kind == .appshot ? "macwindow" : "folder")
                            .font(.metaIcon)
                            .accessibilityHidden(true)
                        Text(provenance).font(.quiet)
                    }
                    .foregroundStyle(palette.ink3.color)
                }
            }
            .padding(.leading, Metric.entryIndent)
        }
        .padding(.horizontal, Metric.rowInset)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(fill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .contentShape(.rect)
        .onHover { rowHovered = $0 }
        .accessibilityAction(named: "Open large") { model.inspect(item) }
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

/// One item, large, with its whole text, on a pane of Liquid Glass. A click outside it, Space, Esc
/// or its close button closes it.
struct InspectOverlay: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @AccessibilityFocusState private var titleFocused: Bool
    let item: MomentItem

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        ZStack {
            Color.black.opacity(0.45)
                .onTapGesture { model.inspect(nil) }
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 16) {
                HStack(spacing: 8) {
                    ItemIcon(item: item)
                    Text(item.title)
                        .font(.sheetTitle)
                        .foregroundStyle(palette.ink.color)
                        .lineLimit(1)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityFocused($titleFocused)
                    Spacer(minLength: 8)
                    Text(model.clock.time(item.capturedAt)).font(.rowTime).foregroundStyle(palette.ink3.color)
                    IconButton(title: "Close", symbol: "xmark", shortcut: "Esc") { model.inspect(nil) }
                        .keyboardShortcut(.cancelAction)
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        if item.hasImage && !model.media.missingPictures.contains(item.id) { AppshotFrame(item: item, picture: model.inspectedPicture ?? model.pictures[item.id]) }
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
                }
            }
            .padding(24)
            .frame(maxWidth: 760, maxHeight: 560)
            .glassSurface(in: .rect(cornerRadius: Metric.cardRadius, style: .continuous), style: .floored)
            .shadow(color: .black.opacity(scheme == .dark ? 0.42 : 0.16), radius: 28, y: 10)
            // Esc still closes it once the text has taken the keyboard.
            .onExitCommand { model.inspect(nil) }
            .padding(32)
        }
        .accessibilityAddTraits(.isModal)
        .onAppear { titleFocused = true }
    }
}
