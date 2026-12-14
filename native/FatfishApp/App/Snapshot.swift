import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// `--snapshot-dir <dir>`: every surface as a 2x PNG, over synthetic data, then quit.
///
/// SwiftUI's ImageRenderer draws each plate, so nothing appears on screen, nothing on screen is
/// captured and no permission is involved. It draws Liquid Glass with its lensing, but nothing
/// AppKit owns: the window's toolbar and search field are stood in for by ToolbarStandIn, and a
/// scroll view's content is laid out flat.
enum Snapshot {
    struct RenderCase {
        let name: String
        let scheme: ColorScheme
        var solid = false
        var expectedSize: CGSize?
        let view: AnyView
        var before: () async -> Void = {}
    }

    static func render(
        cases: [RenderCase],
        model: AppModel,
        to directory: URL,
        okPrefix: String = "",
        failPrefix: String = ""
    ) async -> Int32 {
        // ImageRenderer leaves glass out, and what is on it, until the process has a window that
        // hosts SwiftUI. This one is never put on screen. Measured on macOS 27.2, screen locked.
        let stage = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1, height: 1), styleMask: .borderless, backing: .buffered, defer: false)
        stage.isReleasedWhenClosed = false
        stage.contentView = NSHostingView(rootView: Text(""))
        defer { stage.close() }

        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            for item in cases {
                await item.before()
                let renderer = ImageRenderer(
                    content: item.view
                        .environment(model)
                        .environment(\.colorScheme, item.scheme)
                        .environment(\.isSnapshot, true)
                        .environment(\.solidSurfaces, item.solid))
                renderer.scale = 2
                guard let image = renderer.cgImage,
                    let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
                else {
                    print("\(failPrefix)\(item.name) rendered empty")
                    return 1
                }
                if let expected = item.expectedSize {
                    let expectedW = Int(expected.width * 2)
                    let expectedH = Int(expected.height * 2)
                    guard image.width == expectedW, image.height == expectedH else {
                        print("\(failPrefix)\(item.name) size \(image.width)x\(image.height) != expected \(expectedW)x\(expectedH)")
                        return 1
                    }
                }
                try png.write(to: directory.appendingPathComponent("\(item.name).png"))
                print("\(okPrefix)\(item.name).png \(image.width)x\(image.height)")
            }
            return 0
        } catch {
            print("\(failPrefix)\(error.localizedDescription)")
            return 1
        }
    }

    static func openSyntheticLightbox(
        model: AppModel,
        itemID: String,
        scheme: ColorScheme
    ) async {
        let previousAppearance = NSApp?.appearance
        NSApp?.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        defer { NSApp?.appearance = previousAppearance }
        guard let item = model.moments.flatMap(\.items).first(where: { $0.id == itemID }) else { return }
        model.openLightbox(for: item)
        for _ in 0..<200 {
            if !model.isLoadingLightbox && model.lightboxText != nil { break }
            try? await Task.sleep(for: .milliseconds(5))
        }
    }

    static func syntheticQuickNoteAttachment(scheme: ColorScheme) -> ImageIntake.Attachment {
        let renderer = ImageRenderer(
            content: MiniWindow(picture: .paymentForm, title: "Checkout redesign — payment step")
                .frame(width: 240, height: 150)
                .environment(\.colorScheme, scheme)
        )
        renderer.scale = 2
        let preview = renderer.cgImage.map { NSImage(cgImage: $0, size: NSSize(width: 240, height: 150)) }
        let normalized = NormalizedImage.syntheticPreview(
            width: 1440,
            height: 900,
            preview: preview,
            ocrLines: [
                OCRLine(t: "Apple Pay", c: 0.99),
                OCRLine(t: "Card number, expiry, CVC", c: 0.97),
            ]
        )
        return ImageIntake.Attachment(displayName: "checkout-confirmation.png", normalized: normalized)
    }

    static func write(to directory: URL) async -> Int32 {
        let model = AppModel(options: .current)
        await model.refresh()
        await model.previewForget()
        // The settings plates show forgetting's last step: the only crimson in the app.
        model.confirmForget(immediate: true)
        let onboard = model.onboard
        let timeline = AnyView(WindowStandIn(size: Metric.window))
        let setup = AnyView(FirstRunSetupView().frame(width: Metric.window.width, height: Metric.window.height))
        let plates: [RenderCase] = [
            RenderCase(name: "timeline-light", scheme: .light, view: timeline),
            RenderCase(name: "timeline-dark", scheme: .dark, view: timeline),
            RenderCase(name: "timeline-reduced-transparency", scheme: .light, solid: true, view: timeline),
            RenderCase(name: "pictures-dark", scheme: .dark, expectedSize: Metric.window, view: timeline) {
                model.closeLightbox()
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
            },
            RenderCase(name: "pictures-light", scheme: .light, expectedSize: Metric.window, view: timeline) {
                model.closeLightbox()
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
            },
            RenderCase(name: "lightbox-dark", scheme: .dark, expectedSize: Metric.window, view: timeline) {
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
                await openSyntheticLightbox(model: model, itemID: "i3", scheme: .dark)
            },
            RenderCase(name: "lightbox-light", scheme: .light, expectedSize: Metric.window, view: timeline) {
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
                await openSyntheticLightbox(model: model, itemID: "i3", scheme: .light)
            },
            RenderCase(name: "appshot-hud-light", scheme: .light, view: AnyView(HUDPlate())) {
                model.closeLightbox()
                model.clearSearch()
                await model.refreshTimeline()
            },
            RenderCase(name: "appshot-hud-dark", scheme: .dark, view: AnyView(HUDPlate())),
            RenderCase(name: "quicknote-image-dark", scheme: .dark, view: AnyView(QuickNotePlate())) {
                model.voiceNotesEnabled = true
            },
            RenderCase(name: "quicknote-image-light", scheme: .light, view: AnyView(QuickNotePlate())) {
                model.voiceNotesEnabled = true
            },
            RenderCase(name: "settings-light", scheme: .light, view: AnyView(SettingsPlate())) {
                model.voiceNotesEnabled = false
                model.settingsTab = .sources
            },
            RenderCase(name: "settings-dark", scheme: .dark, view: AnyView(SettingsPlate())) { model.settingsTab = .permissions },
            RenderCase(name: "settings-updates-dark", scheme: .dark, view: AnyView(SettingsPlate())) { model.settingsTab = .updates },
            RenderCase(name: "settings-data-dark", scheme: .dark, view: AnyView(SettingsPlate())) { model.settingsTab = .data },
            RenderCase(name: "timeline-empty-dark", scheme: .dark, view: timeline) { model.setSyntheticEmptyTimeline() },
            RenderCase(name: "setup-welcome-dark", scheme: .dark, view: setup) {
                await model.refresh()
                model.setupStep = .journal
            },
            RenderCase(name: "setup-permissions-light", scheme: .light, view: setup) { model.setupStep = .permissions },
            RenderCase(name: "onboard-ready-light", scheme: .light, view: AnyView(OnboardInAppPlate())) {
                model.setupStep = nil
                await model.explainTask()
                _ = await onboard.starting?.value
            },
            RenderCase(name: "onboard-inapp-light", scheme: .light, view: AnyView(OnboardInAppPlate())) {
                await onboard.shareFrontWindow()
                onboard.surface = .sheet
            },
            RenderCase(name: "onboard-inapp-dark", scheme: .dark, view: AnyView(OnboardInAppPlate())),
            RenderCase(name: "onboard-hud-dark", scheme: .dark, view: AnyView(OnboardHUDPlate())),
            RenderCase(name: "onboard-hud-question-dark", scheme: .dark, view: AnyView(OnboardHUDPlate())) {
                onboard.prompts.insert(OnboardPrompt(id: "turn-30", section: .doneWhen,
                    text: "After you open Payment, what should a customer see if they don’t have a wallet set up? Should checkout offer the card form first, or keep the wallet setup option above it?",
                    turnSeq: 30), at: 0)
            },
            // Light shows the orb listening.
            RenderCase(name: "onboard-hud-light", scheme: .light, view: AnyView(OnboardHUDPlate())) {
                onboard.skipPrompt("turn-30")
                await onboard.toggleMic()
            },
            RenderCase(name: "onboard-hud-private-light", scheme: .light, view: AnyView(OnboardHUDPlate())) {
                onboard.gateNotice = .privacyHold
                onboard.notice = onboard.gateNotice
            },
            RenderCase(name: "onboard-hud-paused-dark", scheme: .dark, view: AnyView(OnboardHUDPlate())) {
                onboard.gateNotice = nil
                onboard.notice = nil
                await onboard.toggleMic()
                onboard.togglePause()
            },
            RenderCase(name: "onboard-edge-states-dark", scheme: .dark, view: AnyView(OnboardEdgeStatesPlate())),
            RenderCase(name: "onboard-review-light", scheme: .light, view: AnyView(OnboardInAppPlate())) {
                await onboard.stopAndReview()
            },
            RenderCase(name: "onboard-review-dark", scheme: .dark, expectedSize: Metric.window, view: AnyView(OnboardInAppPlate())),
            RenderCase(name: "onboard-sign-in-dark", scheme: .dark, view: AnyView(InterviewAssistantPlate(connected: false))),
            RenderCase(name: "onboard-approval-light", scheme: .light, view: AnyView(InterviewAssistantPlate(connected: true))),
            RenderCase(name: "onboard-review-small", scheme: .light, expectedSize: Metric.minWindow, view: AnyView(
                VStack(spacing: 0) { ToolbarStandIn(); OnboardView() }
                    .frame(width: Metric.minWindow.width, height: Metric.minWindow.height)
            )),
            RenderCase(name: "onboard-question-dark", scheme: .dark, view: AnyView(OnboardInAppPlate())) {
                onboard.prompts.insert(OnboardPrompt(id: "turn-32", section: .doneWhen,
                    text: "When you open Payment here, should the wallet appear above the card form on every screen size?",
                    turnSeq: 32, frameSeq: onboard.review?.steps.first?.afterFrame), at: 0)
            },
            RenderCase(name: "onboard-confirm-light", scheme: .light, view: AnyView(OnboardInAppPlate())) {
                onboard.skipPrompt("turn-32")
                if let draft = onboard.draft {
                    let digest = OnboardClient.briefDigest(onboard.handoffMarkdown)
                    onboard.notice = .terminalNeeded(command: "fatfish onboard confirm --slug \(draft.slug) --session-id \(draft.sessionID) --expect-sha256 \(digest)")
                }
            },
        ]
        let status = await render(cases: plates, model: model, to: directory, failPrefix: "Snapshot failed: ")
        guard status == 0 else { return status }
        onboard.dismissNotice()
        guard onboard.review?.steps.count == 2, !onboard.flow.showsHUD else {
            print("onboard: walkthrough review failed")
            return 1
        }
        // A second URL cannot replace the draft under review.
        let current = onboard.draft
        guard let other = URL(string: "fatfish://onboard/other/12345678-0000-4000-8000-000000000033") else { return 1 }
        await model.openFatfishURL(other)
        guard onboard.draft == current, onboard.review != nil else { return 1 }
        guard await rehearseReview(model: model) else {
            print("onboard: opening, correcting or removing evidence failed")
            return 1
        }
        // The made-up walkthrough ends as a real one does: committed, and back at the timeline.
        await model.commitOnboard()
        guard !onboard.isOpen, !model.isShowingOnboard else {
            print("onboard: the made-up brief was not committed")
            return 1
        }
        // The exact same link now leads to a read-only task, even after the
        // temporary walkthrough has gone away. Neither copy action starts capture.
        guard let current, let savedURL = URL(string: current.string) else { return 1 }
        await model.openFatfishURL(savedURL)
        guard model.sheet == .savedTasks, model.selectedSavedTask == current, !onboard.isOpen,
              onboard.recorder == nil, onboard.screen == nil, !onboard.isMicOn,
              await model.copySavedTask(current, brief: false) == .copied("Copied link"),
              case .copied = await model.copySavedTask(current, brief: true),
              let saved = try? await onboard.client.bound(to: current).savedTask() else {
            print("onboard: reopening or copying a saved task failed")
            return 1
        }
        let savedPlate = SavedTasksSheet(preview: saved)
            .background { WindowBackdrop(surface: .sheet) }
        guard await render(cases: [
            RenderCase(name: "onboard-saved-light", scheme: .light, view: AnyView(savedPlate)),
        ], model: model, to: directory) == 0 else { return 1 }
        model.sheet = nil
        model.selectedSavedTask = nil
        // Agent-first opens the same draft with every capture gate closed.
        guard let session = try? await onboard.client.start(mode: .interview),
            let link = OnboardLink(slug: session.slug, sessionID: session.sessionUuid),
            let url = URL(string: link.string) else { return 1 }
        await model.openFatfishURL(url)
        guard onboard.draft == link, onboard.flow.capture == .waiting, onboard.recorder == nil,
            onboard.screen == nil, !onboard.isMicOn, !onboard.flow.showsHUD else { return 1 }
        guard onboard.submit("Move wallets above card entry"), await onboard.flushAnswers() else { return 1 }
        model.closeOnboard()
        await model.openFatfishURL(url)
        guard onboard.brief.sentences.first?.text == "Move wallets above card entry",
            onboard.flow.capture == .waiting, onboard.prompt?.section == .why else { return 1 }
        await onboard.reviewAnswers()
        guard onboard.flow.capture == .stopped, onboard.review?.steps.isEmpty == true,
            onboard.review?.turns.count == 1, onboard.recorder == nil, onboard.screen == nil, !onboard.isMicOn else { return 1 }
        model.closeOnboard()
        guard await rehearseOrbNote() else { print("onboard: preserving a note from the orb failed"); return 1 }
        guard await rehearseRecovery() else { print("onboard: preserving a changed question failed"); return 1 }
        guard await rehearseExpiredInterview() else { print("onboard: recovering text after expiration failed"); return 1 }
        guard await rehearseTimelineSwitch() else { print("onboard: switching between interview and timeline failed"); return 1 }
        return 0
    }

    private static func rehearseTimelineSwitch() async -> Bool {
        let model = AppModel(options: LaunchOptions(arguments: ["--synthetic"], environment: [:]))
        guard model.isSynthetic else { return false }
        defer { model.closeOnboard(); model.shutdown() }
        await model.refreshStatus()
        await model.explainTask()
        await model.refreshTimeline()
        guard model.showsInterview, model.sections.isEmpty else { return false }
        model.isShowingOnboard = false
        await model.refreshDeferredTimeline()
        guard let selection = model.selection, let picture = model.moments.flatMap(\.items).first(where: \.hasImage) else {
            return false
        }
        model.openLightbox(for: picture)
        guard model.lightboxItem != nil else { return false }
        await model.explainTask()
        guard model.lightboxItem == nil, model.lightboxPicture == nil, model.selection == selection else { return false }
        model.scope = .pictures
        await model.refreshTimeline()
        model.isShowingOnboard = false
        await model.refreshDeferredTimeline()
        return model.moments.contains { $0.items.contains { $0.id == picture.id } }
            && model.moments.allSatisfy { $0.items.contains(where: \.hasImage) }
    }

    private static func rehearseOrbNote() async -> Bool {
        let onboard = OnboardModel(synthetic: SyntheticOnboardBackend())
        onboard.open(recentWork: [])
        defer { onboard.close() }
        await onboard.shareFrontWindow()
        guard onboard.flow.isCaptureActive, let first = onboard.brief.evidence.first,
            let last = onboard.brief.evidence.last, first.id != last.id else { return false }
        let state = onboard.workspace
        state.showsChatGPT = true
        onboard.togglePause()
        onboard.togglePause()
        guard onboard.suppressesAutomaticCapture, onboard.flow.capture == .paused, !onboard.canTogglePause else { return false }
        state.showsChatGPT = false
        onboard.managesChatGPT = true
        let settings = InterviewAssistant(onboard: onboard, managing: true)
        onboard.togglePause()
        guard settings.source.text.isEmpty, settings.source.picture == nil, !settings.canAsk,
              !onboard.canAskChatGPT, onboard.suppressesAutomaticCapture, onboard.flow.capture == .paused else { return false }
        onboard.managesChatGPT = false
        onboard.togglePause()
        guard onboard.flow.isCaptureActive else { return false }
        state.updateOrbNote("Use", prompt: nil, evidence: first.id)
        state.updateOrbNote("Use this layout", prompt: nil, evidence: last.id)
        guard onboard.submit(state.orbNote, respondingTo: state.orbQuestion, evidence: state.orbEvidence) else { return false }
        state.updateOrbNote("", prompt: nil)
        await onboard.stopAndReview()
        guard let review = onboard.review, let original = review.sequence(at: first.id),
            review.turns.count == 1, review.turns.first?.answer?.frameSeq == original,
            review.turns.first?.answer?.briefSection == .notes else { return false }
        await onboard.editRetainedFrame(original, keep: false)?.value
        let updated = try? await onboard.client.review()
        return updated?.turns.count == 1 && updated?.turns.first?.answer?.frameSeq == nil
            && updated?.turns.first?.text == "Use this layout"
    }

    private static func rehearseExpiredInterview() async -> Bool {
        for submitting in [true, false] {
            let onboard = OnboardModel(synthetic: SyntheticOnboardBackend())
            onboard.open(recentWork: [])
            guard let slug = await onboard.starting?.value,
                onboard.submit("Keep my answers"), await onboard.flushAnswers(), onboard.pollTask == nil,
                (try? await onboard.client.discard(slug: slug)) != nil else { return false }
            if submitting {
                guard onboard.submit("Preserve this correction") else { return false }
                await onboard.answerTask?.value
                guard onboard.handoffMarkdown.contains("Preserve this correction") else { return false }
            } else {
                await onboard.reviewAnswers()
            }
            guard onboard.isLocalCopy, !onboard.isBusy, onboard.draft == nil, onboard.answerQueue.isEmpty,
                onboard.handoffMarkdown.contains("Keep my answers"), await onboard.flushAnswers() else { return false }
            onboard.close()
        }
        return true
    }

    private static func rehearseRecovery() async -> Bool {
        let onboard = OnboardModel(synthetic: SyntheticOnboardBackend())
        onboard.open(recentWork: [])
        guard let slug = await onboard.starting?.value else { return false }
        let state = onboard.workspace
        state.updateOrbNote("Open the invoice list", prompt: onboard.prompt)
        guard state.orbQuestion == nil,
            onboard.submit(state.orbNote, respondingTo: state.orbQuestion),
            onboard.prompt?.section == .goal, onboard.brief.sentences.first?.section == .notes else { return false }
        state.updateOrbNote("", prompt: nil)
        state.updateAnswer("Export unpaid invoices", prompt: onboard.prompt)
        let question = OnboardPrompt(id: "turn-999", section: .why, text: "Why?", turnSeq: 999)
        onboard.prompts.insert(question, at: 0)
        state.submitAnswer(to: onboard)
        guard onboard.prompt == question, onboard.brief.sentences.first?.section == .goal,
            onboard.submit("For reconciliation"), await onboard.flushAnswers(),
            let poll = try? await onboard.client.poll(slug: slug),
            poll.turns.count == 3, poll.turns.last?.answer?.replyTo == nil else { return false }

        // The last question was already gone when the answer arrived. New
        // answers still have to reach review, with the original sections intact.
        await onboard.reviewAnswers()
        guard onboard.review?.turns.count == 3 else { return false }
        state.stepNotes["step"] = .init(text: "Unfinished step")
        guard !(await onboard.commit()) else { return false }
        state.updateOrbNote("Unfinished note", prompt: nil)
        onboard.pollTask?.cancel()
        onboard.pollTask = nil
        guard (try? await onboard.client.discard(slug: slug)) != nil else { return false }
        await onboard.poll(generation: onboard.sessionGeneration)
        guard onboard.isLocalCopy, !onboard.isEnded, onboard.draft == nil, onboard.review == nil,
            state.answer.contains("Unfinished step"), state.answer.contains("Unfinished note"),
            onboard.handoffMarkdown.contains("Export unpaid invoices"), onboard.handoffMarkdown.contains("Open the invoice list"),
            !onboard.handoffMarkdown.contains("Unfinished"), !onboard.handoffMarkdown.contains("checkout-web"),
            await onboard.flushAnswers(), await onboard.session(generation: onboard.sessionGeneration) == nil,
            !(await onboard.commit()) else { return false }
        await onboard.discard()
        return !onboard.isOpen && !onboard.isLocalCopy
    }

    /// Exercise the app state machine as well as the pictures. No real device,
    /// file-backed journal, permission prompt or system clipboard is involved.
    private static func rehearseReview(model: AppModel) async -> Bool {
        let onboard = model.onboard
        guard model.isSynthetic, let link = onboard.draft, let url = URL(string: link.string),
            let step = onboard.review?.steps.first, let sequence = step.afterFrame,
            let other = onboard.review?.steps.last, other.id != step.id,
            let otherFrame = other.reference, otherFrame != sequence else { return false }
        onboard.workspace.selectedStep = other.id
        let assistant = InterviewAssistant(onboard: onboard)
        guard assistant.source.stepID == other.id, assistant.source.picture?.sequence == otherFrame,
            assistant.source.text.contains(other.observation), !assistant.source.text.contains(step.observation),
            assistant.picture == nil, !assistant.canAsk else { return false }
        onboard.offerFollowUp("What should be in the brief?", frame: otherFrame)
        onboard.workspace.selectedStep = step.id
        guard let followUp = onboard.prompt, followUp.isChatGPTQuestion, followUp.frameSeq == otherFrame else { return false }
        onboard.skipPrompt(followUp.id)
        guard
            let before = step.beforeFrame, before != sequence,
            onboard.explain(step, text: "Keep both payment forms", section: .doneWhen),
            let sentence = onboard.brief.sentences.first(where: { $0.text == "Keep both payment forms" }) else { return false }
        onboard.edit(sentence.id, text: "Show Apple Pay first")
        onboard.edit(sentence.id, text: "Show Apple Pay before card entry")
        guard await onboard.flushAnswers(), let edited = try? await onboard.client.review(),
            edited.turns.count == 1, edited.turns.first?.answer?.frameSeq == sequence,
            edited.turns.first?.text == "Show Apple Pay before card entry" else { return false }
        await onboard.editRetainedFrame(before, keep: true)?.value
        model.closeOnboard()
        await model.openFatfishURL(url)
        guard onboard.draft == link, onboard.pinnedReviewFrames.contains(before), onboard.flow.capture == .stopped,
            onboard.screen == nil, onboard.recorder == nil, onboard.monitor == nil, !onboard.isMicOn, onboard.shareTarget == nil,
            let restored = onboard.brief.sentences.first, restored.section == .doneWhen,
            restored.text == "Show Apple Pay before card entry" else { return false }
        onboard.offerFollowUp("What should happen next?", frame: sequence)
        guard onboard.prompt?.frameSeq == sequence else { return false }
        await onboard.editRetainedFrame(sequence, keep: false)?.value
        guard onboard.review?.timestamp(for: sequence) == nil, onboard.review?.steps.count == 1,
            !onboard.prompts.contains(where: { $0.isChatGPTQuestion }),
            let binding = onboard.answerBindings[restored.id], binding.frameSeq == nil else { return false }
        onboard.redact(restored.id)
        guard await onboard.flushAnswers(), let cleaned = try? await onboard.client.review(),
            cleaned.turns.isEmpty, !onboard.handoffMarkdown.contains("Apple Pay before card entry") else { return false }
        return onboard.submit("Make the wallet easy to find")
    }
}

/// The window as a plate or QA capture: the content, under a stand-in for the toolbar AppKit draws.
struct WindowStandIn: View {
    let size: CGSize

    var body: some View {
        VStack(spacing: 0) {
            ToolbarStandIn()
            TimelineContent(searchActive: false)
        }
        .frame(width: size.width, height: size.height)
    }
}

/// The toolbar's items where the native toolbar puts them. A plate only: the window uses NSToolbar.
struct ToolbarStandIn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let hasUpdate = model.updateState.availableUpdate != nil
        let symbols = (hasUpdate ? ["arrow.down.circle"] : []) + [
            "square.stack.3d.up",
            model.isShowingOnboard ? "text.bubble.fill" : "text.bubble",
            "square.and.pencil",
            "gearshape",
        ]
        HStack(spacing: 8) {
            if !model.isShowingOnboard {
                ScopeBar(selection: .constant(model.scope))
                    .padding(.leading, 72)
            }
            if let sentence = model.sourceAttention { AttentionLabel(sentence: sentence) }
            Spacer()
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(palette.ink2.color)
                Text(model.query.isEmpty ? "Search" : model.query)
                    .foregroundStyle(model.query.isEmpty ? palette.ink2.color : palette.ink.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer(minLength: 0)
                if !model.query.isEmpty {
                    Image(systemName: "xmark.circle.fill")
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                }
            }
            .font(.control)
            .padding(.horizontal, 10)
            .frame(width: 220, height: Metric.controlHeight)
            .glassSurface(style: .subtle)
            .opacity(model.isShowingOnboard ? 0 : 1)
            HStack(spacing: 0) {
                ForEach(symbols, id: \.self) { symbol in
                    Image(systemName: symbol)
                        .font(.control)
                        .foregroundStyle(palette.ink.color)
                        .overlay(alignment: .topTrailing) {
                            if symbol == "arrow.down.circle" || symbol == "square.stack.3d.up" {
                                Circle()
                                    .fill(palette.live.color)
                                    .frame(width: 6, height: 6)
                                    .offset(x: 3, y: -2)
                            }
                        }
                        .frame(width: 32, height: Metric.controlHeight)
                }
            }
            .glassSurface(style: .subtle)
        }
        .padding(.horizontal, Metric.gutter)
        .frame(height: Metric.toolbarHeight)
        // The timeline's tonal surface runs up under the toolbar only when the split is shown.
        .background {
            if model.showsTimelineSplit {
                GeometryReader { proxy in
                    HStack(spacing: 0) {
                        palette.surface.color.frame(width: Metric.clampedTimelineWidth(model.sidebarWidth, windowWidth: proxy.size.width))
                        palette.canvas.color
                    }
                }
            } else {
                palette.canvas.color
            }
        }
    }
}

/// Every capsule the HUD can show, over a made-up desktop for the glass to bend: a design tool with
/// a white artboard on one side, a dark code editor on the other, so each capsule crosses both.
private struct HUDPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        ZStack {
            LinearGradient(
                colors: scheme == .dark ? [RGB(0x2A2D33).color, RGB(0x0E0F12).color] : [RGB(0xE9EBEF).color, RGB(0xBFC4CC).color],
                startPoint: .topLeading, endPoint: .bottomTrailing)
            desktopWindow(.paymentForm, "Checkout redesign — payment step").offset(x: -190, y: -36)
            desktopWindow(.code, "lens.rs — fatfish").offset(x: 200, y: 44)
            VStack(spacing: 12) {
                ForEach(SyntheticFatfishData.hud) { preview in
                    AppshotHUDView(preview: preview, perform: { _ in }, dismiss: {})
                }
            }
        }
        .frame(width: 960, height: 600)
        .background(palette.canvas.color)
    }

    private func desktopWindow(_ picture: SyntheticFatfishData.Picture, _ title: String) -> some View {
        let frame = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        return MiniWindow(picture: picture, title: title)
            .frame(width: 540)
            .clipShape(frame)
            .overlay { frame.strokeBorder(Color.black.opacity(0.18), lineWidth: Metric.hairline) }
            .compositingGroup()
            .shadow(color: .black.opacity(0.3), radius: 24, y: 12)
    }
}

/// The settings sheet as the window presents it, at forgetting's last step.
private struct SettingsPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        let sheet = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        SettingsSheetView()
            .clipShape(sheet)
            .overlay { sheet.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
            .compositingGroup()
            .shadow(color: .black.opacity(scheme == .dark ? 0.45 : 0.12), radius: 22, y: 10)
            .padding(40)
            .background(palette.surface.color)
    }
}

/// The Quick Note sheet with an attached EXIF-stripped picture and opt-in voice dictation button.
private struct QuickNotePlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        let sheet = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        QuickNoteView(
            initialText: "Checkout confirmation banner after switching to Apple Pay.",
            initialAttachment: Snapshot.syntheticQuickNoteAttachment(scheme: scheme)
        )
        .clipShape(sheet)
        .overlay { sheet.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
        .compositingGroup()
        .shadow(color: .black.opacity(scheme == .dark ? 0.45 : 0.12), radius: 22, y: 10)
        .padding(40)
        .background(palette.surface.color)
    }
}
