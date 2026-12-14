import FatfishCore
import InterviewProtocol
import SwiftUI

struct InterviewAssistantSheet: View {
    let onboard: OnboardModel
    @State private var assistant: InterviewAssistant
    @State private var showingPicture = false
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot

    init(onboard: OnboardModel, managing: Bool = false, preview: InterviewAssistant? = nil) {
        self.onboard = onboard
        _assistant = State(initialValue: preview ?? InterviewAssistant(onboard: onboard, managing: managing))
    }

    private var palette: AppPalette { .of(scheme, contrast: contrast) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                DreamyOrb(phase: onboard.flow.phase, diameter: 26, stillImage: true).accessibilityHidden(true)
                Text(assistant.managing ? "ChatGPT" : "Ask ChatGPT").font(.sheetTitle).accessibilityAddTraits(.isHeader)
                Spacer()
                if assistant.account?.state == .connected && assistant.issue != .limit { usage }
            }
            if isSnapshot {
                details
            } else {
                ViewThatFits(in: .vertical) {
                    details.fixedSize(horizontal: false, vertical: true)
                    ScrollView { details }.frame(maxHeight: 360)
                }
            }
            HStack(spacing: 8) {
                if let title = assistant.busy {
                    ProgressView().controlSize(.small)
                    Text(title).font(.quiet).foregroundStyle(palette.ink2.color).lineLimit(2)
                }
                Spacer(minLength: 4)
                Button(assistant.managing && assistant.busy == nil ? "Done" : "Cancel") { dismiss() }
                    .buttonStyle(PillButtonStyle()).keyboardShortcut(.cancelAction)
                if assistant.issue == .limit {
                    usage.buttonStyle(PillButtonStyle(kind: .primary))
                } else if !assistant.managing && assistant.account?.state == .connected && !assistant.welcome {
                    // Click only. Return in the editor must never send a request.
                    Button(assistant.picture == nil ? "Send text" : "Send text and picture", action: assistant.ask)
                        .buttonStyle(PillButtonStyle(kind: assistant.canAsk ? .primary : .quiet))
                        .disabled(!assistant.canAsk || (onboard.isSynthetic && !isSnapshot))
                }
            }
        }
        .foregroundStyle(palette.ink.color)
        .padding(22)
        .frame(width: 472)
        .presentationSizing(.fitted)
        .onAppear { if !isSnapshot { assistant.start() } }
        .onDisappear { assistant.close() }
        .onChange(of: assistant.managing ? onboard.canManageChatGPT : onboard.canAskChatGPT) { _, available in
            if !available { dismiss() }
        }
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(assistant.managing
                ? "Connect an account to ask follow-up questions in Explain a task. You choose what to send to OpenAI each time."
                : "Ask one follow-up using your ChatGPT plan or credits. Review the text and any picture before you send them to OpenAI.")
                .font(.readingBody).foregroundStyle(palette.ink2.color).fixedSize(horizontal: false, vertical: true)
            if assistant.welcome {
                VStack(alignment: .leading, spacing: 10) {
                    Text("You’re using your ChatGPT plan").font(.controlStrong)
                    Text("You can check usage and change limits in ChatGPT settings.").font(.readingBody)
                    Button("Got it") { assistant.welcome = false }.buttonStyle(PillButtonStyle(kind: .primary))
                }
            } else {
                accountControls
                if !assistant.managing, assistant.account?.state == .connected { preview }
            }
            if let message {
                Text(message).font(.compactControl).foregroundStyle(palette.ink2.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var accountControls: some View {
        @Bindable var session = assistant
        return VStack(alignment: .leading, spacing: 12) {
            if !assistant.accounts.isEmpty {
                HStack {
                    if isSnapshot {
                        HStack(spacing: 5) {
                            Text(verbatim: assistant.account?.name ?? "Choose account")
                            Image(systemName: "chevron.down").font(.metaIcon)
                        }
                    } else {
                        Menu {
                            ForEach(assistant.accounts) { profile in
                                Button {
                                    assistant.choose(profile.id)
                                } label: {
                                    if profile.id == assistant.selected { Label(profile.name, systemImage: "checkmark") }
                                    else { Text(verbatim: profile.name) }
                                }
                            }
                            Button("Add account…") {
                                assistant.choose(nil)
                                assistant.signIn(as: nil)
                            }
                        } label: {
                            Text(verbatim: assistant.account?.name ?? "Choose account").lineLimit(1)
                        }
                        .accessibilityLabel("ChatGPT account")
                        .menuStyle(.borderlessButton).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer()
                    if let account = assistant.account, account.state != .signedOut {
                        Button("Sign out", action: assistant.signOut).buttonStyle(QuietTextButtonStyle())
                    }
                }
            }
            if assistant.account == nil && !assistant.accounts.isEmpty {
                Text("Choose a ChatGPT account or add another.").font(.quiet).foregroundStyle(palette.ink2.color)
            } else if assistant.account?.state == .connected {
                if assistant.managing {
                    Text("Using ChatGPT plan").font(.compactControl)
                } else if !assistant.models.isEmpty {
                    HStack {
                        Text("Using ChatGPT plan").font(.compactControl)
                        Spacer()
                        if isSnapshot {
                            Text(verbatim: assistant.models.first?.name ?? "").font(.controlStrong)
                        } else {
                            Picker("Model", selection: $session.model) {
                                ForEach(assistant.models) { model in Text(verbatim: model.name).tag(model.id) }
                            }
                            .labelsHidden().fixedSize()
                        }
                    }
                }
                if assistant.issue == .signIn || assistant.issue == .permission {
                    Button("Sign in again…") { assistant.signIn(as: assistant.selected) }
                } else if !assistant.managing && (assistant.models.isEmpty || assistant.issue == .missingModel) {
                    Button("Reload models") { assistant.choose(assistant.selected) }.buttonStyle(PillButtonStyle())
                }
            } else if assistant.busy == nil {
                if assistant.account?.state == .needsPermission && assistant.issue == nil {
                    Text("Sign in again to allow Fatfish to use this account’s ChatGPT plan.")
                        .font(.quiet).foregroundStyle(palette.ink2.color).fixedSize(horizontal: false, vertical: true)
                }
                Button("Continue with ChatGPT") { assistant.signIn(as: assistant.selected) }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .accessibilityHint("Opens your browser. This does not send any task material.")
                Text(onboard.flow.isCaptureActive
                    ? "Sign-in pauses sharing and opens your browser. This Mac saves your session in a private, unencrypted file until you sign out."
                    : "Sign-in opens your browser. This Mac saves your session in a private, unencrypted file until you sign out.")
                    .font(.quiet).foregroundStyle(palette.ink2.color).fixedSize(horizontal: false, vertical: true)
            }
        }
        .disabled(assistant.busy != nil || (onboard.isSynthetic && !isSnapshot))
    }

    private var preview: some View {
        @Bindable var session = assistant
        return VStack(alignment: .leading, spacing: 8) {
            Text("What to share").font(.controlStrong)
            if isSnapshot {
                Text(verbatim: assistant.text).font(.readingBody).padding(10)
                    .frame(maxWidth: .infinity, minHeight: 96, alignment: .topLeading)
                    .background(palette.quietFill, in: RoundedRectangle(cornerRadius: Metric.rowRadius))
            } else {
                TextEditor(text: $session.text)
                    .font(.readingBody).scrollContentBackground(.hidden).padding(6)
                    .frame(height: 106)
                    .background(palette.quietFill, in: RoundedRectangle(cornerRadius: Metric.rowRadius))
                    .accessibilityLabel("Exact text to send to ChatGPT")
                    .overlay(alignment: .topLeading) {
                        if assistant.text.isEmpty {
                            Text("Describe what you’re trying to do…").font(.readingBody)
                                .foregroundStyle(palette.ink2.color).padding(11).allowsHitTesting(false)
                        }
                    }
            }
            if onboard.flow.showsHUD {
                Text("Stop and review the walkthrough to choose a picture.").font(.quiet)
                    .foregroundStyle(palette.ink2.color).fixedSize(horizontal: false, vertical: true)
            } else if assistant.source.picture != nil {
                HStack(spacing: 10) {
                    if let picture = assistant.picture {
                        Button { showingPicture = true } label: {
                            Image(decorative: picture.image, scale: 1).resizable().scaledToFit().frame(width: 92, height: 58)
                                .clipShape(RoundedRectangle(cornerRadius: 5))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Inspect the picture to send")
                        .popover(isPresented: $showingPicture) {
                            Image(decorative: picture.image, scale: 1).resizable().scaledToFit()
                                .frame(maxWidth: 680, maxHeight: 430).padding()
                        }
                        Text("Includes the whole picture. Check for private details.").font(.quiet)
                        Button("Remove", action: assistant.togglePicture).buttonStyle(QuietTextButtonStyle())
                    } else {
                        Button(action: assistant.togglePicture) {
                            Label("Include this step’s picture", systemImage: "photo.badge.plus")
                        }
                        .buttonStyle(QuietTextButtonStyle())
                    }
                }
            }
        }
        .disabled(assistant.busy != nil || assistant.stale)
    }

    @ViewBuilder private var usage: some View {
        if isSnapshot {
            Text("Manage usage").font(.compactControl).foregroundStyle(palette.ink2.color)
        } else {
            Link("Manage usage", destination: URL(string: "https://chatgpt.com/settings/usage")!)
                .font(.compactControl).disabled(onboard.isSynthetic)
        }
    }

    private var message: String? {
        if assistant.stale { return "The walkthrough changed. Close this preview and check it again." }
        if assistant.revised { return "The text was cleaned locally. Review it again before sending." }
        if assistant.pictureUnavailable { return "This picture is unavailable. You can still send text." }
        if assistant.text.utf8.count > InterviewPreview.maxTextBytes { return "Shorten the text to send it." }
        if onboard.isSynthetic && !isSnapshot { return "Sign-in is off for this synthetic walkthrough." }
        guard let issue = assistant.issue else {
            return assistant.pausedForLogin ? "The walkthrough is still paused." : nil
        }
        switch issue {
        case .cancelled: return "Sign-in cancelled."
        case .unavailable: return "ChatGPT is unavailable. You can continue the local interview."
        case .busy: return "Another ChatGPT request is still in progress."
        case .signIn: return "Sign in again to continue."
        case .permission: return "This account hasn’t enabled ChatGPT plan usage for Fatfish."
        case .wrongAccount: return "That sign-in belongs to another account. Choose Add account to use it."
        case .verification: return "Couldn’t verify this sign-in. Please try again."
        case .storage: return "Couldn’t access the private connection file on this Mac."
        case .offline: return "Couldn’t reach OpenAI. Check your connection before trying again."
        case .limit: return "You’ve reached a usage limit. Check your plan or try again later."
        case .missingModel: return "Reload models or choose another model that supports this request."
        case .invalidPreview: return "Please check your text and picture."
        case .noQuestion: return "ChatGPT didn’t return a complete question. Nothing was added."
        case .remoteSignOut: return "Signed out on this Mac. Disconnect Fatfish in ChatGPT settings to finish revoking access."
        case .timedOut: return "Sign-in expired. You can try again."
        }
    }
}
