import FatfishCore
import FatfishOnboard
import SwiftUI

/// A reopened answer may cite a frame outside the short live filmstrip.
/// Resolve the reference from the same review as the selected sentence.
struct WalkthroughReference: View {
    let review: WalkthroughReview
    let sequence: Int64
    let label: String
    @State private var showing = false

    var body: some View {
        if let timestamp = review.timestamp(for: sequence) {
            Button { showing = true } label: {
                Label("See frame", systemImage: "photo")
            }
            .buttonStyle(PillButtonStyle(compact: true))
            .popover(isPresented: $showing) {
                WalkthroughFrameView(label: label, sessionID: review.sessionUuid, sequence: sequence,
                    timestamp: timestamp, click: review.steps.first { $0.clickPoint?.frameSeq == sequence }?.clickPoint)
                    .id("\(review.sessionUuid)/\(sequence)").frame(width: 350).padding(12)
            }
            .onChange(of: sequence) { showing = false }
        }
    }
}

/// The identity includes the draft and the retained frame, never a pathname.
/// The current pair stays small. Only an open inspector holds a larger image.
struct WalkthroughFrameView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    let label: String
    let sessionID: String
    let sequence: Int64
    let timestamp: Int64
    var click: WalkthroughReview.ClickPoint?
    @State private var showsClick = true

    @State private var thumbnail: WalkthroughImage.Thumbnail?
    @State private var enlargedImage: CGImage?
    @State private var enlargementFailed = false
    @State private var failed = false
    @State private var attempt = 0
    @State private var expanded = false
    @State private var hovered = false
    @State private var confirmingRemoval = false

    private var palette: AppPalette { .of(scheme, contrast: contrast) }
    private var pinned: Bool { model.onboard.pinnedReviewFrames.contains(sequence) }
    private var current: Bool {
        guard let review = model.onboard.review else { return false }
        return review.sessionUuid == sessionID && review.timestamp(for: sequence) == timestamp
    }
    private var canShowClick: Bool {
        guard let click, click.frameSeq == sequence else { return false }
        if model.isSynthetic { return true }
        return thumbnail?.sourceWidth == click.width && thumbnail?.sourceHeight == click.height
    }
    private var ready: Bool { current && (thumbnail != nil || model.isSynthetic) }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            let shape = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
            Button {
                if failed { attempt += 1 } else if ready { expanded = true }
            } label: {
                Rectangle().fill(palette.quietFill)
                    .aspectRatio(1.6, contentMode: .fit)
                    .overlay { content }
                    .overlay { marker }
                    .clipShape(shape)
                    .pictureRim(in: shape, color: hovered ? .accentColor : palette.border.color, contrast: contrast)
                    .overlay(alignment: .topTrailing) {
                        if hovered && ready {
                            Image(systemName: "arrow.up.left.and.arrow.down.right")
                                .font(.metaIcon).frame(width: 24, height: 24)
                                .background(.regularMaterial, in: Circle()).padding(6)
                                .allowsHitTesting(false)
                        }
                    }
                    .contentShape(shape)
            }
            .buttonStyle(.plain)
            .onHover { hovered = $0 }
            .animation(reduceMotion ? nil : Motion.press, value: hovered)
            .disabled(!failed && !ready)
            .accessibilityLabel(failed ? "Retry loading \(label.lowercased()) frame" : "Enlarge \(label.lowercased()) frame")
            .help(failed ? "Try loading the frame again" : "Inspect this frame")
            HStack(spacing: 5) {
                Text(label)
                if pinned {
                    Image(systemName: "pin.fill").accessibilityLabel("Kept")
                }
            }
            .font(.dayHeader).foregroundStyle(palette.ink2.color)
        }
        .task(id: attempt) { await load() }
        .sheet(isPresented: $expanded) { inspector.task { await enlarge() } }
        .onChange(of: expanded) { _, open in
            if !open {
                enlargedImage = nil
                enlargementFailed = false
            }
        }
        .onChange(of: current) { _, available in
            if !available {
                expanded = false
                thumbnail = nil
                enlargedImage = nil
            }
        }
    }

    @ViewBuilder private var content: some View {
        if current && model.isSynthetic, let picture = SyntheticOnboardData.pictures[timestamp],
            let frame = SyntheticOnboardData.frames.first(where: { $0.id == timestamp }) {
            MiniWindow(picture: picture, title: frame.windowTitle).accessibilityHidden(true)
        } else if current, let image = enlargedImage ?? thumbnail?.image {
            Image(decorative: image, scale: 1).resizable().scaledToFit()
        } else if failed {
            Label("Try again", systemImage: "arrow.clockwise").font(.control)
        } else {
            ProgressView().controlSize(.small).accessibilityLabel("Loading frame")
        }
    }

    @ViewBuilder private var marker: some View {
        if current && canShowClick && showsClick, let click {
            GeometryReader { proxy in
                if let point = click.position(in: proxy.size, frame: sequence) {
                    let diameter: CGFloat = expanded ? 22 : 13
                    ZStack {
                        Circle().stroke(Color.white, lineWidth: 4)
                        Circle().stroke(Color.accentColor, lineWidth: 2)
                    }
                    .frame(width: diameter, height: diameter)
                    .shadow(color: .black.opacity(0.28), radius: 2, y: 1)
                    .position(point)
                }
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }

    private var inspector: some View {
        VStack(spacing: 14) {
            HStack {
                Text(label).font(.sheetTitle).accessibilityAddTraits(.isHeader)
                if enlargementFailed {
                    Text("Showing preview").font(.quiet).foregroundStyle(palette.ink2.color)
                }
                Spacer()
                if canShowClick {
                    Toggle("Show click", isOn: $showsClick).toggleStyle(.checkbox)
                }
                Button("Done") { expanded = false }.keyboardShortcut(.cancelAction)
            }
            Group {
                if current { content }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay { marker }
            .background(palette.quietFill, in: RoundedRectangle(cornerRadius: Metric.rowRadius))
            .clipShape(RoundedRectangle(cornerRadius: Metric.rowRadius))
            HStack {
                Button("Remove frame", role: .destructive) { confirmingRemoval = true }
                    .confirmationDialog("Remove this frame from the walkthrough?", isPresented: $confirmingRemoval) {
                        Button("Remove frame", role: .destructive) {
                            expanded = false
                            model.onboard.editRetainedFrame(sequence, keep: false)
                        }
                    } message: {
                        Text("Your notes stay in the brief. The picture will no longer be available through the link.")
                    }
                Spacer()
                Button {
                    model.onboard.editRetainedFrame(sequence, keep: true)
                } label: {
                    Label(pinned ? "Kept" : "Keep this frame", systemImage: pinned ? "pin.fill" : "pin")
                }
                .disabled(pinned)
            }
            .disabled(!current || model.onboard.isBusy || model.onboard.proposal != nil)
        }
        .padding(18)
        .frame(minWidth: 520, idealWidth: 820, maxWidth: .infinity, minHeight: 360, idealHeight: 580, maxHeight: .infinity)
        .presentationSizing(.fitted)
    }

    private func load() async {
        guard current, !model.isSynthetic, thumbnail == nil, !Task.isCancelled else { return }
        failed = false
        let generation = model.onboard.sessionGeneration
        do {
            let data = try await model.onboard.client.preview(sequence, at: timestamp)
            guard !Task.isCancelled, model.onboard.isActive(generation), current else { return }
            let decoded = await WalkthroughImage.thumbnail(data)
            guard !Task.isCancelled, model.onboard.isActive(generation), current else { return }
            thumbnail = decoded
            failed = decoded == nil
        } catch {
            if !Task.isCancelled, model.onboard.isActive(generation), current { failed = true }
        }
    }

    private func enlarge() async {
        guard expanded, current, !model.isSynthetic, let thumbnail, thumbnail.needsLargerImage else { return }
        let generation = model.onboard.sessionGeneration
        let data = try? await model.onboard.client.preview(sequence, at: timestamp)
        guard !Task.isCancelled, expanded, current, model.onboard.isActive(generation) else { return }
        if let data, let larger = await thumbnail.enlarged(from: data) {
            guard !Task.isCancelled, expanded, current, model.onboard.isActive(generation) else { return }
            enlargedImage = larger
        } else if !Task.isCancelled && expanded && current {
            enlargementFailed = true
        }
    }
}
