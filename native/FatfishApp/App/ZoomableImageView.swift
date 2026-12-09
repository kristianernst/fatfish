import AppKit
import FatfishCore
import SwiftUI

/// Zoomable and pannable image stage for the multimodal Lightbox (`1.0x`–`8.0x`).
/// Supports trackpad pinch, double-click zoom (`1x <-> 2.5x`), clamped drag-to-pan,
/// compact overlay controls (`−`, percentage badge, `+`, `Fit`), and optional
/// Vision normalized bounding-box overlays for on-demand `⌘F` OCR match highlights.
struct ZoomableImageView: View {
    static let minZoom: CGFloat = 1.0
    static let maxZoom: CGFloat = 8.0
    static let doubleTapZoom: CGFloat = 2.5
    static let canvasInset: CGFloat = 18
    static let controlsBottomPadding: CGFloat = 12
    /// Total bottom clearance reserved so the 1.0x fitted image sits cleanly above the zoom capsule.
    static let controlsReservedHeight: CGFloat = Metric.compactControlHeight + 8 + controlsBottomPadding + 10
    private static let zoomStops: [CGFloat] = [1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 6.0, 8.0]

    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    let image: NSImage
    /// Normalized bounding boxes in Vision's bottom-left coordinate space (`0...1`).
    var highlightBoxes: [CGRect] = []
    /// Optional index into `highlightBoxes` for the currently active `⌘F` match.
    var activeHighlightIndex: Int? = nil
    /// Changing this identifier resets zoom and pan back to `1.0x`.
    var resetID: String = ""

    @State private var scale: CGFloat = minZoom
    @State private var activeMagnification: CGFloat = 1.0
    @State private var offset: CGSize = .zero
    @State private var dragDelta: CGSize = .zero
    @State private var fitHovered = false

    private var effectiveScale: CGFloat {
        Self.clampZoom(scale * activeMagnification)
    }

    private var effectiveOffset: CGSize {
        CGSize(width: offset.width + dragDelta.width, height: offset.height + dragDelta.height)
    }

    private var isAtDefaultZoom: Bool {
        scale <= Self.minZoom + 0.001 && abs(offset.width) < 0.5 && abs(offset.height) < 0.5
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let imageAspect = Self.aspectRatio(of: image)

        GeometryReader { proxy in
            let viewportSize = proxy.size
            let fittedSize = Self.fittedImageSize(aspectRatio: imageAspect, in: viewportSize)
            let displayScale = effectiveScale
            let displayOffset = Self.clampedOffset(
                effectiveOffset,
                scale: displayScale,
                fittedSize: fittedSize,
                viewportSize: viewportSize
            )

            let baseCenterOffsetY: CGFloat = displayScale <= Self.minZoom + 0.001
                ? -(Self.controlsReservedHeight - Self.canvasInset) / 2
                : 0

            ZStack {
                Color.clear
                imageStage(fittedSize: fittedSize, displayScale: displayScale, palette: palette)
                    .scaleEffect(displayScale, anchor: .center)
                    .offset(x: displayOffset.width, y: displayOffset.height + baseCenterOffsetY)
            }
            .frame(width: viewportSize.width, height: viewportSize.height)
            .contentShape(.rect)
            .clipped()
            .gesture(
                SpatialTapGesture(count: 2)
                    .onEnded { value in
                        toggleDoubleClickZoom(
                            at: value.location,
                            fittedSize: fittedSize,
                            viewportSize: viewportSize
                        )
                    }
            )
            .simultaneousGesture(
                MagnifyGesture()
                    .onChanged { value in
                        activeMagnification = value.magnification
                    }
                    .onEnded { value in
                        let nextScale = Self.clampZoom(scale * value.magnification)
                        activeMagnification = 1.0
                        if nextScale <= Self.minZoom + 0.01 {
                            scale = Self.minZoom
                            offset = .zero
                        } else {
                            scale = nextScale
                            offset = Self.clampedOffset(
                                offset,
                                scale: nextScale,
                                fittedSize: fittedSize,
                                viewportSize: viewportSize
                            )
                        }
                    }
            )
            .simultaneousGesture(
                DragGesture(minimumDistance: 2)
                    .onChanged { value in
                        guard scale > Self.minZoom + 0.001 else { return }
                        let proposed = CGSize(
                            width: offset.width + value.translation.width,
                            height: offset.height + value.translation.height
                        )
                        let clamped = Self.clampedOffset(
                            proposed,
                            scale: effectiveScale,
                            fittedSize: fittedSize,
                            viewportSize: viewportSize
                        )
                        dragDelta = CGSize(
                            width: clamped.width - offset.width,
                            height: clamped.height - offset.height
                        )
                    }
                    .onEnded { value in
                        guard scale > Self.minZoom + 0.001 else {
                            dragDelta = .zero
                            return
                        }
                        let proposed = CGSize(
                            width: offset.width + value.translation.width,
                            height: offset.height + value.translation.height
                        )
                        offset = Self.clampedOffset(
                            proposed,
                            scale: scale,
                            fittedSize: fittedSize,
                            viewportSize: viewportSize
                        )
                        dragDelta = .zero
                    }
            )
            .overlay(alignment: .bottom) {
                zoomControls(
                    displayScale: displayScale,
                    fittedSize: fittedSize,
                    viewportSize: viewportSize,
                    palette: palette
                )
            }
            .onChange(of: viewportSize) { _, newSize in
                let nextFitted = Self.fittedImageSize(aspectRatio: imageAspect, in: newSize)
                offset = Self.clampedOffset(offset, scale: scale, fittedSize: nextFitted, viewportSize: newSize)
            }
        }
        .onChange(of: resetID) { _, _ in
            scale = Self.minZoom
            activeMagnification = 1.0
            offset = .zero
            dragDelta = .zero
        }
    }

    private func imageStage(fittedSize: CGSize, displayScale: CGFloat, palette: AppPalette) -> some View {
        let shape = RoundedRectangle(cornerRadius: Metric.groupRadius, style: .continuous)
        return Image(nsImage: image)
            .resizable()
            .interpolation(.high)
            .frame(width: fittedSize.width, height: fittedSize.height)
            .overlay {
                if !highlightBoxes.isEmpty {
                    highlightOverlay(in: fittedSize, displayScale: displayScale, palette: palette)
                }
            }
            .clipShape(shape)
            .shadow(color: .black.opacity(scheme == .dark ? 0.34 : 0.10), radius: 14, y: 4)
    }

    private func highlightOverlay(in imageSize: CGSize, displayScale: CGFloat, palette: AppPalette) -> some View {
        let strokeScale = max(0.5, 1.0 / max(displayScale, 1.0))
        return ZStack(alignment: .topLeading) {
            ForEach(Array(highlightBoxes.enumerated()), id: \.offset) { index, box in
                let rawRect = Self.swiftUIRect(fromVisionBox: box, in: imageSize)
                let padded = rawRect.insetBy(dx: -2, dy: -1.5)
                    .intersection(CGRect(origin: .zero, size: imageSize))
                if !padded.isNull && padded.width > 0 && padded.height > 0 {
                    let isActive = index == activeHighlightIndex
                    let boxShape = RoundedRectangle(cornerRadius: 3, style: .continuous)
                    boxShape
                        .fill(palette.attention.color.opacity(isActive ? 0.34 : 0.20))
                        .overlay {
                            boxShape.stroke(
                                palette.attention.color.opacity(isActive ? 0.92 : 0.62),
                                lineWidth: (isActive ? 1.5 : 1.0) * strokeScale
                            )
                        }
                        .frame(width: padded.width, height: padded.height)
                        .offset(x: padded.minX, y: padded.minY)
                }
            }
        }
        .frame(width: imageSize.width, height: imageSize.height, alignment: .topLeading)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private func zoomControls(
        displayScale: CGFloat,
        fittedSize: CGSize,
        viewportSize: CGSize,
        palette: AppPalette
    ) -> some View {
        let percent = Int((displayScale * 100).rounded())
        return HStack(spacing: 4) {
            ZoomControlButton(
                title: "Zoom out",
                symbol: "minus",
                shortcut: "⌘−",
                disabled: scale <= Self.minZoom + 0.001
            ) {
                stepZoom(direction: -1, fittedSize: fittedSize, viewportSize: viewportSize)
            }
            .keyboardShortcut("-", modifiers: .command)

            Text("\(percent)%")
                .font(.rowTime)
                .foregroundStyle(palette.ink.color)
                .frame(minWidth: 42)
                .accessibilityLabel("Zoom \(percent) percent")

            ZoomControlButton(
                title: "Zoom in",
                symbol: "plus",
                shortcut: "⌘+",
                disabled: scale >= Self.maxZoom - 0.001
            ) {
                stepZoom(direction: 1, fittedSize: fittedSize, viewportSize: viewportSize)
            }
            .keyboardShortcut("+", modifiers: .command)
            .background {
                Button("") {
                    stepZoom(direction: 1, fittedSize: fittedSize, viewportSize: viewportSize)
                }
                .keyboardShortcut("=", modifiers: .command)
                .opacity(0)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }

            Button("Fit") {
                resetZoom()
            }
            .buttonStyle(.plain)
            .font(.compactControl)
            .foregroundStyle(isAtDefaultZoom ? palette.ink3.color : palette.ink.color)
            .padding(.horizontal, 8)
            .frame(height: Metric.compactControlHeight)
            .background(fitHovered && !isAtDefaultZoom ? palette.hoverFill : .clear, in: .capsule)
            .contentShape(.capsule)
            .disabled(isAtDefaultZoom)
            .onHover { fitHovered = $0 }
            .keyboardShortcut("0", modifiers: .command)
            .help("Fit image (⌘0)")
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 4)
        .glassSurface(in: .capsule, style: .floored)
        .padding(.bottom, Self.controlsBottomPadding)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Zoom controls")
    }

    private func toggleDoubleClickZoom(at location: CGPoint, fittedSize: CGSize, viewportSize: CGSize) {
        let animation = reduceMotion ? Motion.reduced : Motion.quick
        withAnimation(animation) {
            if scale > Self.minZoom + 0.01 {
                scale = Self.minZoom
                offset = .zero
            } else {
                let targetScale = Self.doubleTapZoom
                let dx = location.x - viewportSize.width / 2
                let dy = location.y - viewportSize.height / 2
                let proposed = CGSize(
                    width: -dx * (targetScale - 1.0),
                    height: -dy * (targetScale - 1.0)
                )
                scale = targetScale
                offset = Self.clampedOffset(
                    proposed,
                    scale: targetScale,
                    fittedSize: fittedSize,
                    viewportSize: viewportSize
                )
            }
        }
    }

    private func stepZoom(direction: Int, fittedSize: CGSize, viewportSize: CGSize) {
        let target: CGFloat
        if direction > 0 {
            target = Self.zoomStops.first { $0 > scale + 0.01 } ?? Self.maxZoom
        } else {
            target = Self.zoomStops.last { $0 < scale - 0.01 } ?? Self.minZoom
        }
        let animation = reduceMotion ? Motion.reduced : Motion.quick
        withAnimation(animation) {
            scale = Self.clampZoom(target)
            if scale <= Self.minZoom + 0.001 {
                scale = Self.minZoom
                offset = .zero
            } else {
                offset = Self.clampedOffset(offset, scale: scale, fittedSize: fittedSize, viewportSize: viewportSize)
            }
        }
    }

    private func resetZoom() {
        let animation = reduceMotion ? Motion.reduced : Motion.quick
        withAnimation(animation) {
            scale = Self.minZoom
            activeMagnification = 1.0
            offset = .zero
            dragDelta = .zero
        }
    }

    // MARK: Pure Geometry Helpers

    static func clampZoom(_ value: CGFloat) -> CGFloat {
        guard value.isFinite else { return minZoom }
        return min(max(value, minZoom), maxZoom)
    }

    static func aspectRatio(of image: NSImage) -> CGFloat {
        if let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil), cg.width > 0, cg.height > 0 {
            return CGFloat(cg.width) / CGFloat(cg.height)
        }
        if image.size.width > 0, image.size.height > 0 {
            return image.size.width / image.size.height
        }
        return 16.0 / 10.0
    }

    static func fittedImageSize(
        aspectRatio: CGFloat,
        in viewportSize: CGSize,
        inset: CGFloat = canvasInset
    ) -> CGSize {
        let safeAspect = aspectRatio > 0 && aspectRatio.isFinite ? aspectRatio : 16.0 / 10.0
        let availW = max(viewportSize.width - inset * 2, 1)
        let availH = max(viewportSize.height - inset - controlsReservedHeight, 1)
        if availW / availH > safeAspect {
            return CGSize(width: availH * safeAspect, height: availH)
        } else {
            return CGSize(width: availW, height: availW / safeAspect)
        }
    }

    static func clampedOffset(
        _ proposed: CGSize,
        scale: CGFloat,
        fittedSize: CGSize,
        viewportSize: CGSize,
        inset: CGFloat = canvasInset
    ) -> CGSize {
        guard scale > minZoom + 0.001 else { return .zero }
        let availW = max(viewportSize.width - inset * 2, 1)
        let availH = max(viewportSize.height - inset * 2, 1)
        let maxX = max((fittedSize.width * scale - availW) / 2, 0)
        let maxY = max((fittedSize.height * scale - availH) / 2, 0)
        return CGSize(
            width: min(max(proposed.width, -maxX), maxX),
            height: min(max(proposed.height, -maxY), maxY)
        )
    }

    /// Converts a Vision normalized bounding box (origin at bottom-left, `0...1`)
    /// into SwiftUI coordinates (origin at top-left) within `imageSize`.
    static func swiftUIRect(fromVisionBox box: CGRect, in imageSize: CGSize) -> CGRect {
        let minX = min(max(box.minX, 0), 1)
        let maxX = min(max(box.maxX, 0), 1)
        let minY = min(max(box.minY, 0), 1)
        let maxY = min(max(box.maxY, 0), 1)
        guard maxX > minX, maxY > minY else { return .zero }
        return CGRect(
            x: minX * imageSize.width,
            y: (1.0 - maxY) * imageSize.height,
            width: (maxX - minX) * imageSize.width,
            height: (maxY - minY) * imageSize.height
        )
    }
}

private struct ZoomControlButton: View {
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
                .frame(width: Metric.compactControlHeight, height: Metric.compactControlHeight)
                .background(hovered && !disabled ? palette.hoverFill : .clear, in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .onHover { hovered = $0 }
        .help("\(title) (\(shortcut))")
        .accessibilityLabel(title)
    }
}
