import CoreGraphics
import FatfishAppKit
import FatfishCore
import FatfishOnboard
import Foundation
import InterviewProtocol
import Observation

/// Owns the approval sheet for one draft and one selection. Its subprocess gets
/// no journal path or access to the capture pipe. Closing the sheet cancels it.
@Observable
final class InterviewAssistant {
    let source: InterviewSelection
    let generation: UInt64
    let managing: Bool
    var text: String
    var accounts: [InterviewAccount] = []
    var selected: UUID?
    var models: [InterviewModel] = []
    var model = ""
    var issue: InterviewIssue?
    var welcome = false
    var busy: String?
    var pausedForLogin = false
    var picture: Picture?
    var pictureUnavailable = false
    var revised = false
    var stale = false

    struct Picture {
        let original: Data
        let png: Data
        let image: CGImage

        @concurrent static func prepare(_ original: Data) async -> Self? {
            guard let image = await WalkthroughImage.decode(original),
                  !Task.isCancelled, let file = OnboardFrameEncoder.png(image) else { return nil }
            return Self(original: original, png: file.data, image: image)
        }
    }

    @ObservationIgnored private var current: Task<Void, Never>?
    @ObservationIgnored private var transport: FatfishTransport?
    private weak var onboard: OnboardModel?

    init(onboard: OnboardModel, managing: Bool = false) {
        self.onboard = onboard
        self.managing = managing
        generation = onboard.sessionGeneration
        let initial = managing
            ? InterviewSelection(brief: TaskBrief(title: ""), review: nil, selectedStep: nil)
            : InterviewSelection(brief: onboard.brief, review: onboard.review, selectedStep: onboard.workspace.selectedStep)
        source = initial
        text = initial.text
    }

    var account: InterviewAccount? { accounts.first(where: { $0.id == selected }) }

    private var active: OnboardModel? {
        guard !Task.isCancelled, let onboard else { return nil }
        if managing {
            return onboard.managesChatGPT && onboard.canManageChatGPT ? onboard : nil
        }
        guard onboard.isActive(generation), onboard.canAskChatGPT else { return nil }
        return onboard
    }

    func close() {
        current?.cancel()
        current = nil
        transport?.shutdown()
        transport = nil
        picture = nil
    }

    func start() {
        guard let onboard = active, !onboard.isSynthetic, transport == nil else { return }
        let helper = Bundle.main.bundleURL.appending(path: "Contents/Helpers/fatfish-interview")
        transport = FatfishTransport(executable: helper, maxReplyBytes: 96 * 1_024,
                                     requestTimeout: .seconds(310), viewsDirectory: helper.deletingLastPathComponent())
        perform("Checking connection…") { assistant in
            guard let reply = await assistant.request(.accounts), reply.issue == nil else { return }
            if reply.accounts.count == 1, let first = reply.accounts.first {
                assistant.selected = first.id
                if !assistant.managing, first.state == .connected { await assistant.loadModels(first.id) }
            }
        }
    }

    func choose(_ id: UUID?) {
        guard busy == nil else { return }
        selected = id
        models = []
        model = ""
        issue = nil
        welcome = false
        if !managing, let id, account?.state == .connected {
            perform("Loading models…") { await $0.loadModels(id) }
        }
    }

    func signIn(as id: UUID?) {
        perform("Waiting for your browser…") { assistant in
            guard let onboard = assistant.active else { return }
            // Never share sign-in screens as part of a demonstration. Leave
            // resuming to the person, even after cancellation.
            if onboard.flow.isCaptureActive {
                onboard.togglePause()
                assistant.pausedForLogin = true
            }
            guard !onboard.flow.isCaptureActive else { return }
            if let reply = await assistant.request(.signIn(account: id)), let selected = reply.selected {
                assistant.selected = selected
                assistant.models = []
                assistant.model = ""
                if reply.issue == nil, assistant.account?.state == .connected {
                    assistant.welcome = reply.firstPlanUse
                    if !assistant.managing { await assistant.loadModels(selected) }
                }
            }
        }
    }

    func signOut() {
        guard let selected else { return }
        perform("Signing out…") { assistant in
            _ = await assistant.request(.signOut(account: selected))
            assistant.welcome = false
            assistant.model = ""
            assistant.models = []
        }
    }

    func togglePicture() {
        guard !managing, busy == nil, let frame = source.picture else { return }
        if picture != nil { picture = nil; return }
        perform("Preparing the picture…") { assistant in
            guard let onboard = assistant.active else { return }
            guard let data = try? await onboard.client.preview(frame.sequence, at: frame.timestamp),
                  let picture = await Picture.prepare(data), assistant.active != nil else {
                assistant.pictureUnavailable = true
                return
            }
            assistant.picture = picture
            assistant.pictureUnavailable = false
        }
    }

    var canAsk: Bool {
        guard !managing, account?.state == .connected, models.contains(where: { $0.id == model }),
              issue != .permission, issue != .signIn, issue != .limit,
              !welcome, !stale, busy == nil, active != nil else { return false }
        return InterviewPreview(text: text, picture: picture?.png).valid
    }

    func ask() {
        guard canAsk, let selected else { return }
        guard let approved = InterviewSelection.approved(text: text, picture: picture?.png) else {
            text = InterviewSelection.clean(text)
            revised = true
            return
        }
        let chosen = model
        perform("Asking ChatGPT…") { assistant in
            guard await assistant.stillCurrent() else {
                assistant.stale = true
                assistant.picture = nil
                return
            }
            let request = InterviewRequest.ask(account: selected, model: chosen, preview: approved)
            guard let reply = await assistant.request(request), let question = reply.question,
                  reply.issue == nil, reply.selected == selected,
                  let onboard = assistant.active else { return }
            guard await assistant.stillCurrent() else { assistant.stale = true; return }
            let safe = InterviewSelection.clean(question)
            guard !safe.isEmpty, safe.count <= 240 else { assistant.issue = .noQuestion; return }
            onboard.offerFollowUp(safe, frame: assistant.source.picture?.sequence)
            onboard.workspace.showsChatGPT = false
        }
    }

    /// The frame can disappear between preview and approval (or while the
    /// request is in flight). Never silently substitute a different frame.
    private func stillCurrent() async -> Bool {
        guard let onboard = active else { return false }
        var review = onboard.review
        if source.stepID != nil {
            guard let fresh = try? await onboard.client.review(), active != nil else { return false }
            review = fresh
        }
        if let picture {
            guard let frame = source.picture,
                  let pixels = try? await onboard.client.preview(frame.sequence, at: frame.timestamp),
                  pixels == picture.original else { return false }
        }
        guard active != nil else { return false }
        let selection = InterviewSelection(brief: onboard.brief, review: review, selectedStep: onboard.workspace.selectedStep)
        return selection == source && onboard.review?.sessionUuid == review?.sessionUuid
    }

    private func loadModels(_ id: UUID) async {
        busy = "Loading models…"
        guard let reply = await request(.models(account: id)), reply.selected == selected else { return }
        models = reply.models
        model = models.first?.id ?? ""
    }

    private func perform(_ title: String, _ operation: @escaping @MainActor (InterviewAssistant) async -> Void) {
        guard busy == nil, let onboard = active, !onboard.isSynthetic, transport != nil else { return }
        busy = title
        issue = nil
        revised = false
        current = Task { [weak self] in
            guard let self, active != nil else { return }
            await operation(self)
            busy = nil
            current = nil
        }
    }

    private func request(_ request: InterviewRequest) async -> InterviewReply? {
        guard let onboard = active, !onboard.isSynthetic, let transport else { return nil }
        if managing {
            switch request {
            case .accounts, .signIn, .signOut: break
            case .models, .ask: return nil
            }
        }
        do {
            let data = try await Self.encode(request)
            guard !Task.isCancelled, data.count <= InterviewRequest.maxInputBytes, active != nil else { return nil }
            let output = try await transport.run([], stdin: data)
            guard active != nil else { return nil }
            let result = try JSONDecoder().decode(InterviewReply.self, from: output)
            if !result.accounts.isEmpty || result.issue == nil { accounts = result.accounts }
            issue = result.issue
            return result
        } catch {
            if !Task.isCancelled { issue = .unavailable }
            return nil
        }
    }

    @concurrent private static func encode(_ request: InterviewRequest) async throws -> Data {
        try JSONEncoder().encode(request)
    }
}
