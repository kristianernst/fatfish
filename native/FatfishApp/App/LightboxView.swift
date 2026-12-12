import AppKit
import FatfishCore
import SwiftUI
import Vision

/// Splits full captured text into its separate accessibility/note group ("From the app")
/// and on-device OCR group ("Seen in the picture") at the canonical `## Visible screen text` marker.
struct LightboxTextSections: Equatable, Sendable {
    static let ocrHeading = "## Visible screen text\n"
    private static let bareHeading = "## Visible screen text"

    let fromApp: String
    let fromPicture: String

    static func split(_ rawText: String) -> LightboxTextSections {
        let normalized = rawText.replacingOccurrences(of: "\r\n", with: "\n")
        if normalized.hasPrefix(ocrHeading) {
            let ocr = String(normalized.dropFirst(ocrHeading.count))
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return LightboxTextSections(fromApp: "", fromPicture: ocr)
        }
        let marker = "\n" + ocrHeading
        if let range = normalized.range(of: marker) {
            let app = String(normalized[..<range.lowerBound])
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let ocr = String(normalized[range.upperBound...])
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return LightboxTextSections(fromApp: app, fromPicture: ocr)
        }
        if normalized.trimmingCharacters(in: .whitespacesAndNewlines) == bareHeading {
            return LightboxTextSections(fromApp: "", fromPicture: "")
        }
        return LightboxTextSections(
            fromApp: normalized.trimmingCharacters(in: .whitespacesAndNewlines),
            fromPicture: ""
        )
    }

    static func matchRanges(of query: String, in text: String) -> [Range<String.Index>] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty, !text.isEmpty else { return [] }
        var ranges: [Range<String.Index>] = []
        var cursor = text.startIndex
        while cursor < text.endIndex,
            let found = text.range(of: needle, options: [.caseInsensitive], range: cursor..<text.endIndex)
        {
            ranges.append(found)
            cursor = found.upperBound
        }
        return ranges
    }
}

/// Deterministic sizing for the full-page two-pane Lightbox alongside the live sidebar.
struct LightboxLayout: Equatable, Sendable {
    static let outerPadding: CGFloat = 0
    static let minRightPaneWidth: CGFloat = 210
    static let maxRightPaneWidth: CGFloat = 360

    let cardWidth: CGFloat
    let cardHeight: CGFloat
    let leftPaneWidth: CGFloat
    let rightPaneWidth: CGFloat

    static func metrics(for containerSize: CGSize) -> LightboxLayout {
        let cardWidth = max(containerSize.width - outerPadding * 2, 1)
        let cardHeight = max(containerSize.height - outerPadding * 2, 1)
        let idealRight = (cardWidth * 0.35).rounded()
        let rightPaneWidth = min(max(idealRight, minRightPaneWidth), min(maxRightPaneWidth, cardWidth * 0.44))
        let leftPaneWidth = max(cardWidth - rightPaneWidth, 1)
        return LightboxLayout(
            cardWidth: cardWidth,
            cardHeight: cardHeight,
            leftPaneWidth: leftPaneWidth,
            rightPaneWidth: rightPaneWidth
        )
    }
}

/// Multimodal Lightbox: a zoomable/pannable picture stage with visual similarity strip beside
/// separated readable text ("From the app" and "Seen in the picture") and `⌘F` find-in-text +
/// on-demand Vision bounding-box image highlights.
struct LightboxView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var isSnapshot

    let item: MomentItem

    @State private var showFind = false
    @State private var findQuery = ""
    @State private var activeMatchIndex = 0
    @State private var imageHighlightBoxes: [CGRect] = []
    @FocusState private var findFocused: Bool
    @FocusState private var containerFocused: Bool
    @AccessibilityFocusState private var titleFocused: Bool

    private var rawDisplayText: String {
        if let loaded = model.lightboxText {
            return loaded
        }
        if model.isLoadingLightbox {
            return ""
        }
        return item.body
    }

    private var textSections: LightboxTextSections {
        LightboxTextSections.split(rawDisplayText)
    }

    private var appMatchRanges: [Range<String.Index>] {
        LightboxTextSections.matchRanges(of: findQuery, in: textSections.fromApp)
    }

    private var pictureMatchRanges: [Range<String.Index>] {
        LightboxTextSections.matchRanges(of: findQuery, in: textSections.fromPicture)
    }

    private var totalMatches: Int {
        appMatchRanges.count + pictureMatchRanges.count
    }

    private var clampedMatchIndex: Int {
        guard totalMatches > 0 else { return 0 }
        return ((activeMatchIndex % totalMatches) + totalMatches) % totalMatches
    }

    private var activeImageHighlightIndex: Int? {
        guard totalMatches > 0,
            !imageHighlightBoxes.isEmpty,
            imageHighlightBoxes.count == pictureMatchRanges.count
        else { return nil }
        let idx = clampedMatchIndex - appMatchRanges.count
        guard idx >= 0, idx < imageHighlightBoxes.count else { return nil }
        return idx
    }

    private struct VisionHighlightKey: Equatable {
        let itemID: String
        let query: String
        let pictureMatchCount: Int
        let hasPicture: Bool
    }

    private var visionKey: VisionHighlightKey {
        VisionHighlightKey(
            itemID: item.id,
            query: showFind ? findQuery.trimmingCharacters(in: .whitespacesAndNewlines) : "",
            pictureMatchCount: pictureMatchRanges.count,
            hasPicture: model.lightboxPicture != nil
        )
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)

        GeometryReader { proxy in
            let layout = LightboxLayout.metrics(for: proxy.size)
            HStack(spacing: 0) {
                leftPane(palette: palette)
                    .frame(width: layout.leftPaneWidth, height: layout.cardHeight)
                    .background(palette.surface.color)

                rightPane(palette: palette)
                    .frame(width: layout.rightPaneWidth, height: layout.cardHeight)
                    .background(palette.canvas.color)
            }
            .frame(width: layout.cardWidth, height: layout.cardHeight)
            .focusable(interactions: .edit)
            .focused($containerFocused)
            .focusEffectDisabled()
            .onKeyPress(phases: .down, action: handleKeyPress)
            .onExitCommand { handleEscape() }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Lightbox: \(item.title)")
        .onAppear {
            titleFocused = true
            containerFocused = true
        }
        .onChange(of: item.id) { _, _ in
            activeMatchIndex = 0
            imageHighlightBoxes = []
        }
        .onChange(of: findQuery) { _, _ in
            activeMatchIndex = 0
        }
        .task(id: visionKey) {
            await updateImageHighlights(for: visionKey)
        }
    }

    // MARK: Left Pane (Visual Stage + Similar Strip)

    private func leftPane(palette: AppPalette) -> some View {
        VStack(spacing: 0) {
            Group {
                if let picture = model.lightboxPicture {
                    ZoomableImageView(
                        image: picture,
                        highlightBoxes: imageHighlightBoxes,
                        activeHighlightIndex: activeImageHighlightIndex,
                        resetID: item.id
                    )
                } else if model.isLoadingLightbox {
                    VStack(spacing: 10) {
                        ProgressView()
                            .controlSize(.small)
                        Text("Loading picture…")
                            .font(.quiet)
                            .foregroundStyle(palette.ink3.color)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    VStack(spacing: 8) {
                        Image(systemName: "photo")
                            .font(.emptySymbol)
                            .foregroundStyle(palette.icon.color)
                            .accessibilityHidden(true)
                        Text(item.hasImage ? "Picture unavailable" : "No picture saved")
                            .font(.emptyTitle)
                            .foregroundStyle(palette.ink.color)
                        Text(
                            item.hasImage
                                ? "This image is no longer available on disk. Its captured text is still readable beside it."
                                : "Only text was saved for this item."
                        )
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: 260)
                    }
                    .padding(24)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .onSecondaryClick { point in
                let hasLiveImage = model.lightboxPicture != nil || (item.hasImage && !model.media.missingPictures.contains(item.id))
                let surface: CaptureMenuSurface = hasLiveImage ? .image(inLightbox: true) : .text(inLightbox: true)
                model.openCaptureMenu(item, surface: surface, at: point)
            }

            if !model.lightboxSimilar.isEmpty {
                similarStrip(palette: palette)
            }
        }
    }

    private func similarStrip(palette: AppPalette) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            SectionLabel(text: "Looks like", inset: 2)
            if isSnapshot {
                HStack(spacing: 8) {
                    ForEach(model.lightboxSimilar) { hit in
                        SimilarHitChip(hit: hit) {
                            model.openLightbox(for: hit.item)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .clipped()
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(model.lightboxSimilar) { hit in
                            SimilarHitChip(hit: hit) {
                                model.openLightbox(for: hit.item)
                            }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.horizontal, 12)
        .padding(.top, 10)
        .padding(.bottom, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.panel.color.opacity(scheme == .dark ? 0.55 : 0.7))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Looks like")
    }

    // MARK: Right Pane (Header, Find Bar, Separated Text Groups)

    private func rightPane(palette: AppPalette) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            header(palette: palette)

            if showFind {
                findBar(palette: palette)
                    .padding(.horizontal, 18)
                    .padding(.bottom, 12)
                    .transition(.opacity)
            }

            if isSnapshot {
                textBody(palette: palette)
                    .padding(.horizontal, 18)
                    .padding(.bottom, 18)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .clipped()
            } else {
                ScrollViewReader { proxy in
                    ScrollView {
                        textBody(palette: palette)
                            .padding(.horizontal, 18)
                            .padding(.bottom, 20)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .onChange(of: activeMatchIndex) { _, _ in
                        guard totalMatches > 0 else { return }
                        let targetSection = clampedMatchIndex < appMatchRanges.count ? "from-app" : "from-picture"
                        withAnimation(reduceMotion ? Motion.reduced : Motion.quick) {
                            proxy.scrollTo(targetSection, anchor: .top)
                        }
                    }
                }
            }
        }
        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: showFind)
    }

    private func header(palette: AppPalette) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                ItemIcon(item: item, size: Metric.headerIcon)
                    .padding(.top, 2)

                VStack(alignment: .leading, spacing: 3) {
                    Text(item.title)
                        .font(.sheetTitle)
                        .foregroundStyle(palette.ink.color)
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityFocused($titleFocused)

                    Text(headerSubtitle)
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                        .lineLimit(1)
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                GlassEffectContainer(spacing: 6) {
                    HStack(spacing: 6) {
                        LiquidGlassCircleButton(title: "Find in text", symbol: "magnifyingglass", shortcut: "⌘F") {
                            openFind()
                        }
                        .keyboardShortcut("f", modifiers: .command)

                        LiquidGlassCircleButton(title: "Close", symbol: "xmark", shortcut: "Esc") {
                            model.closeLightbox()
                        }
                    }
                }
            }

            ViewThatFits(in: .horizontal) {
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
                .fixedSize(horizontal: true, vertical: false)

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
                        title: "Copy",
                        tooltip: "Copy sanitized context brief for this capture"
                    ) {
                        Task { await model.copyAgentPrompt(for: item) }
                    } icon: {
                        Image(systemName: "doc.on.doc")
                            .font(.metaIcon)
                            .accessibilityHidden(true)
                    }
                }
                .fixedSize(horizontal: true, vertical: false)
            }
        }
        .padding(.horizontal, 18)
        .padding(.top, 16)
        .padding(.bottom, 14)
        .contentShape(.rect)
        .onSecondaryClick { point in
            model.openCaptureMenu(item, surface: .text(inLightbox: true), at: point)
        }
    }

    private var headerSubtitle: String {
        let when = "\(model.clock.day(item.capturedAt)) · \(model.clock.time(item.capturedAt))"
        if let provenance = item.provenance, !provenance.isEmpty {
            return "\(provenance) · \(when)"
        }
        return when
    }

    private func findBar(palette: AppPalette) -> some View {
        let trimmed = findQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        return HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.compactControl)
                .foregroundStyle(palette.ink3.color)
                .accessibilityHidden(true)

            TextField("Find in text", text: $findQuery)
                .textFieldStyle(.plain)
                .font(.control)
                .foregroundStyle(palette.ink.color)
                .focused($findFocused)
                .onSubmit { stepMatch(1) }
                .onExitCommand { closeFind() }

            if !trimmed.isEmpty {
                Text(totalMatches > 0 ? "\(clampedMatchIndex + 1) of \(totalMatches)" : "0 matches")
                    .font(.rowTime)
                    .foregroundStyle(palette.ink3.color)
                    .fixedSize()
            }

            FindStepButton(
                title: "Previous match",
                symbol: "chevron.up",
                shortcut: "⇧⌘G",
                disabled: totalMatches == 0
            ) {
                stepMatch(-1)
            }
            .keyboardShortcut("g", modifiers: [.command, .shift])

            FindStepButton(
                title: "Next match",
                symbol: "chevron.down",
                shortcut: "⌘G",
                disabled: totalMatches == 0
            ) {
                stepMatch(1)
            }
            .keyboardShortcut("g", modifiers: .command)

            FindStepButton(
                title: "Close find",
                symbol: "xmark",
                shortcut: "Esc",
                disabled: false
            ) {
                closeFind()
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(palette.surface.color, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Find in text")
    }

    @ViewBuilder
    private func textBody(palette: AppPalette) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            if let error = model.lightboxError {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.circle")
                        .font(.control)
                        .foregroundStyle(palette.ink2.color)
                        .accessibilityHidden(true)
                    Text(error)
                        .font(.quiet)
                        .foregroundStyle(palette.ink.color)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button("Retry") { model.openLightbox(for: item) }
                        .buttonStyle(PillButtonStyle(compact: true))
                }
                .padding(10)
                .background(palette.quietFill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
            }

            if model.isLoadingLightbox && model.lightboxText == nil {
                Text("Loading text…")
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .padding(.top, 4)
            } else {
                let sections = textSections
                if !sections.fromApp.isEmpty {
                    textGroup(
                        id: "from-app",
                        label: item.kind == .note ? "Note" : "From the app",
                        text: sections.fromApp,
                        matches: appMatchRanges,
                        globalMatchOffset: 0,
                        font: item.kind == .code ? .readingCode : .readingBody,
                        palette: palette
                    )
                    .onSecondaryClick { point in
                        model.openCaptureMenu(item, surface: .text(inLightbox: true, screenTextOnly: false), at: point)
                    }
                }

                if !sections.fromPicture.isEmpty {
                    textGroup(
                        id: "from-picture",
                        label: "Seen in the picture",
                        text: sections.fromPicture,
                        matches: pictureMatchRanges,
                        globalMatchOffset: appMatchRanges.count,
                        font: .readingBody,
                        palette: palette
                    )
                    .onSecondaryClick { point in
                        model.openCaptureMenu(item, surface: .text(inLightbox: true, screenTextOnly: true), at: point)
                    }
                }

                if sections.fromApp.isEmpty && sections.fromPicture.isEmpty && model.lightboxError == nil {
                    Text("No captured text for this item.")
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                        .padding(.top, 4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(.rect)
                        .onSecondaryClick { point in
                            model.openCaptureMenu(item, surface: .text(inLightbox: true, screenTextOnly: false), at: point)
                        }
                }
            }
        }
    }

    private func textGroup(
        id: String,
        label: String,
        text: String,
        matches: [Range<String.Index>],
        globalMatchOffset: Int,
        font: Font,
        palette: AppPalette
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            SectionLabel(text: label, inset: 4)
            Text(highlightedText(text, matches: matches, globalMatchOffset: globalMatchOffset, palette: palette))
                .font(font)
                .lineSpacing(Metric.bodyLineSpacing)
                .foregroundStyle(palette.ink2.color)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .modifier(SelectableText())
                .padding(12)
                .background(palette.surface.color, in: .rect(cornerRadius: Metric.groupRadius, style: .continuous))
        }
        .id(id)
    }

    private func highlightedText(
        _ text: String,
        matches: [Range<String.Index>],
        globalMatchOffset: Int,
        palette: AppPalette
    ) -> AttributedString {
        var attributed = AttributedString(text)
        guard showFind, !matches.isEmpty else { return attributed }
        let current = clampedMatchIndex
        let activeFill = palette.attention.color.opacity(scheme == .dark ? 0.42 : 0.34)
        let passiveFill = palette.attention.color.opacity(scheme == .dark ? 0.20 : 0.16)
        for (localIndex, range) in matches.enumerated() {
            guard let start = AttributedString.Index(range.lowerBound, within: attributed),
                let end = AttributedString.Index(range.upperBound, within: attributed)
            else { continue }
            let isCurrent = (globalMatchOffset + localIndex) == current
            attributed[start..<end].backgroundColor = isCurrent ? activeFill : passiveFill
            if isCurrent {
                attributed[start..<end].foregroundColor = palette.ink.color
            }
        }
        return attributed
    }

    // MARK: Actions & Keyboard

    private func openFind() {
        showFind = true
        findFocused = true
    }

    private func closeFind() {
        showFind = false
        findQuery = ""
        activeMatchIndex = 0
        imageHighlightBoxes = []
        findFocused = false
        containerFocused = true
    }

    private func handleEscape() {
        if model.activeMenu != nil {
            model.dismissMenu()
        } else if showFind {
            closeFind()
        } else {
            model.closeLightbox()
        }
    }

    private func stepMatch(_ delta: Int) {
        guard totalMatches > 0 else { return }
        activeMatchIndex = (clampedMatchIndex + delta + totalMatches) % totalMatches
    }

    private func handleKeyPress(_ press: KeyPress) -> KeyPress.Result {
        if press.modifiers == [.command, .shift], press.characters.lowercased() == "c", item.hasImage {
            Task { await model.copyScreenshot(of: item) }
            return .handled
        }
        if press.modifiers.contains(.command) { return .ignored }
        if press.key == .escape {
            handleEscape()
            return .handled
        }
        if press.key == .space, !showFind, !findFocused {
            model.closeLightbox()
            return .handled
        }
        return .ignored
    }

    // MARK: On-Demand Vision Bounding Box Lookup

    private func updateImageHighlights(for key: VisionHighlightKey) async {
        guard !isSnapshot, !model.isSynthetic else {
            if !imageHighlightBoxes.isEmpty { imageHighlightBoxes = [] }
            return
        }
        guard !key.query.isEmpty,
            key.pictureMatchCount > 0,
            key.hasPicture,
            let picture = model.lightboxPicture,
            let cgImage = picture.cgImage(forProposedRect: nil, context: nil, hints: nil)
        else {
            if !imageHighlightBoxes.isEmpty { imageHighlightBoxes = [] }
            return
        }

        // Brief debounce while typing so rapid keystrokes cancel intermediate Vision runs cleanly.
        try? await Task.sleep(for: .milliseconds(120))
        guard !Task.isCancelled else { return }

        let boxes = await LightboxVisionMatcher.findBoundingBoxes(in: cgImage, query: key.query)
        guard !Task.isCancelled, visionKey == key else { return }
        imageHighlightBoxes = boxes
    }
}

// MARK: Similar Strip Chip

private struct SimilarHitChip: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false

    let hit: SimilarHit
    let action: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let thumbShape = RoundedRectangle(cornerRadius: 6, style: .continuous)
        let fill = hovered ? palette.selection.color : palette.canvas.color

        Button(action: action) {
            HStack(spacing: 8) {
                thumbnail(palette: palette)
                    .frame(width: 44, height: 28)
                    .clipShape(thumbShape)

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(hit.item.title)
                            .font(.compactControl)
                            .foregroundStyle(palette.ink.color)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        Text(matchPercentLabel)
                            .font(.quiet)
                            .foregroundStyle(palette.ink2.color)
                            .fixedSize()
                    }
                    Text(metadataLine)
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                        .lineLimit(1)
                }
                .frame(minWidth: 168, idealWidth: 236, maxWidth: 256, alignment: .leading)
            }
            .padding(.horizontal, 7)
            .padding(.vertical, 6)
            .background(fill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .onSecondaryClick { point in
            model.openCaptureMenu(hit.item, surface: .similarHit, at: point)
        }
        .task(id: hit.item.id) {
            await model.ensurePicture(for: hit.item)
        }
        .help("Open \(hit.item.title)")
        .accessibilityLabel("\(hit.item.title), \(matchPercentLabel), \(tilesChangedLabel)")
    }

    @ViewBuilder
    private func thumbnail(palette: AppPalette) -> some View {
        if let thumb = model.pictures[hit.item.id] {
            Image(nsImage: thumb)
                .resizable()
                .scaledToFill()
        } else if model.isSynthetic, let drawn = SyntheticFatfishData.pictures[hit.item.id] {
            MiniWindow(picture: drawn, title: hit.item.title)
        } else {
            ZStack {
                palette.surface.color
                ItemIcon(item: hit.item, size: Metric.icon)
            }
        }
    }

    private var matchPercentLabel: String {
        let similarity = max(0.0, min(1.0, 1.0 - hit.distance))
        let percent = Int((similarity * 100.0).rounded())
        return "\(percent)% match"
    }

    private var tilesChangedLabel: String {
        hit.changedTiles == 1 ? "1 tile changed" : "\(hit.changedTiles) tiles changed"
    }

    private var metadataLine: String {
        let source = hit.item.provenance ?? hit.item.app.name
        return "\(source) · \(model.clock.time(hit.item.capturedAt)) · \(tilesChangedLabel)"
    }
}

private struct FindStepButton: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false

    let title: String
    let symbol: String
    let shortcut: String
    let disabled: Bool
    let action: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        Button(action: action) {
            Image(systemName: symbol)
                .font(.compactControl)
                .foregroundStyle(disabled ? palette.ink3.color : hovered ? palette.ink.color : palette.ink2.color)
                .frame(width: 22, height: 22)
                .background(hovered && !disabled ? palette.hoverFill : .clear, in: .rect(cornerRadius: 6, style: .continuous))
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .onHover { hovered = $0 }
        .help("\(title) (\(shortcut))")
        .accessibilityLabel(title)
    }
}

// MARK: On-Demand Vision Text Locator (Zero Persistence)

/// Runs strictly on-device `VNRecognizeTextRequest` revision 3 on an already-decoded `CGImage`
/// off `@MainActor` to compute transient normalized bounding boxes for `⌘F` matches inside
/// "Seen in the picture". Boxes are never written to disk or persisted in the journal.
private nonisolated enum LightboxVisionMatcher {
    private static let workerQueue = DispatchQueue(
        label: "org.fatfish.lightbox.vision-highlight",
        qos: .userInitiated
    )

    private final class CancelBox: @unchecked Sendable {
        private let lock = NSLock()
        private var request: VNRecognizeTextRequest?
        private var cancelled = false

        init() {}

        func attach(_ request: VNRecognizeTextRequest) -> Bool {
            lock.lock()
            defer { lock.unlock() }
            if cancelled { return false }
            self.request = request
            return true
        }

        func cancel() {
            lock.lock()
            cancelled = true
            let current = request
            lock.unlock()
            current?.cancel()
        }
    }

    static func findBoundingBoxes(in cgImage: CGImage, query: String) async -> [CGRect] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !Task.isCancelled else { return [] }
        let cancelBox = CancelBox()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                workerQueue.async {
                    let boxes = performLookup(cgImage: cgImage, query: trimmed, cancelBox: cancelBox)
                    continuation.resume(returning: boxes)
                }
            }
        } onCancel: {
            cancelBox.cancel()
        }
    }

    private static func performLookup(
        cgImage: CGImage,
        query: String,
        cancelBox: CancelBox
    ) -> [CGRect] {
        autoreleasepool {
            let request = VNRecognizeTextRequest()
            request.revision = VNRecognizeTextRequestRevision3
            request.recognitionLevel = .accurate
            request.usesLanguageCorrection = false
            request.automaticallyDetectsLanguage = false
            guard cancelBox.attach(request) else { return [] }

            let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
            do {
                try handler.perform([request])
            } catch {
                return []
            }
            guard let observations = request.results, !observations.isEmpty else { return [] }

            // Strict total order top-to-bottom (`midY` descending), then group overlapping visual
            // rows and sort each row left-to-right (`minX` ascending) so box indices align with
            // "Seen in the picture" reading order without violating strict weak ordering.
            let sortedByY = observations.sorted { lhs, rhs in
                if lhs.boundingBox.midY != rhs.boundingBox.midY {
                    return lhs.boundingBox.midY > rhs.boundingBox.midY
                }
                if lhs.boundingBox.minX != rhs.boundingBox.minX {
                    return lhs.boundingBox.minX < rhs.boundingBox.minX
                }
                return lhs.boundingBox.maxY > rhs.boundingBox.maxY
            }

            var ordered: [VNRecognizedTextObservation] = []
            ordered.reserveCapacity(sortedByY.count)
            var currentRow: [VNRecognizedTextObservation] = [sortedByY[0]]
            var anchorTop = sortedByY[0].boundingBox.maxY
            var anchorBottom = sortedByY[0].boundingBox.minY
            var anchorHeight = max(sortedByY[0].boundingBox.height, 0)

            func flushRow() {
                if currentRow.count > 1 {
                    currentRow.sort { lhs, rhs in
                        if lhs.boundingBox.minX != rhs.boundingBox.minX {
                            return lhs.boundingBox.minX < rhs.boundingBox.minX
                        }
                        return lhs.boundingBox.midY > rhs.boundingBox.midY
                    }
                }
                ordered.append(contentsOf: currentRow)
                currentRow.removeAll(keepingCapacity: true)
            }

            for observation in sortedByY.dropFirst() {
                let box = observation.boundingBox
                let itemHeight = max(box.height, 0)
                let minH = min(anchorHeight, itemHeight)
                let overlap = min(anchorTop, box.maxY) - max(anchorBottom, box.minY)
                let sameRow = minH > 0
                    ? overlap >= 0.5 * minH
                    : abs(box.midY - (anchorTop + anchorBottom) * 0.5) < 1e-6
                if sameRow {
                    currentRow.append(observation)
                } else {
                    flushRow()
                    currentRow.append(observation)
                    anchorTop = box.maxY
                    anchorBottom = box.minY
                    anchorHeight = itemHeight
                }
            }
            flushRow()

            var boxes: [CGRect] = []
            for observation in ordered {
                guard let candidate = observation.topCandidates(1).first else { continue }
                let text = candidate.string
                var cursor = text.startIndex
                while cursor < text.endIndex,
                    let range = text.range(of: query, options: [.caseInsensitive], range: cursor..<text.endIndex)
                {
                    if let subBox = try? candidate.boundingBox(for: range)?.boundingBox {
                        boxes.append(subBox)
                    } else {
                        boxes.append(observation.boundingBox)
                    }
                    cursor = range.upperBound
                }
            }
            return boxes
        }
    }
}
