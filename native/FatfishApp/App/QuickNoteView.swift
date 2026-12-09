import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// ⌘N: a note, stored as the notes source stores them. Supports plain text, pasted/dropped/picked
/// EXIF-stripped images, and opt-in on-device voice dictation.
struct QuickNoteView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var isSnapshot

    @State private var text = ""
    @State private var editing = false
    @State private var refusal: String?
    @State private var isSaving = false
    @State private var isScanningImage = false
    @State private var isDropTargeted = false
    @State private var attachment: ImageIntake.Attachment?
    @State private var scanGeneration = 0
    @State private var scanTask: Task<Void, Never>?
    @State private var voice = VoiceNoteController()

    init(initialText: String = "", initialAttachment: ImageIntake.Attachment? = nil) {
        _text = State(initialValue: initialText)
        _attachment = State(initialValue: initialAttachment)
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let field = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        let hasText = !text.allSatisfy(\.isWhitespace)
        let attachmentNeedsCaption = attachment.map { $0.normalized.ocr.lines.isEmpty } ?? false
        let canSave = hasText || (attachment != nil && !attachmentNeedsCaption)
        let feedback = refusal ?? voice.notice

        VStack(alignment: .leading, spacing: 12) {
            editorSurface(palette: palette, field: field)

            if let attachment {
                AttachmentPreviewRow(
                    attachment: attachment,
                    disabled: isSaving
                ) {
                    removeAttachment()
                }
            }

            if isScanningImage || isSaving || voice.isListening || feedback != nil {
                statusRow(palette: palette, feedback: feedback)
            }

            HStack(spacing: 6) {
                IconButton(title: "Attach image", symbol: "photo.badge.plus") {
                    pickImageFile()
                }
                .disabled(isSaving || isScanningImage)

                if model.voiceNotesEnabled {
                    VoiceMicButton(
                        isListening: voice.isListening,
                        isStarting: voice.isStarting,
                        disabled: isSaving
                    ) {
                        toggleVoiceDictation()
                    }
                }

                Spacer(minLength: 8)

                Button("Cancel") { dismiss() }
                    .buttonStyle(PillButtonStyle())
                    .keyboardShortcut(.cancelAction)
                    .disabled(isSaving)

                Button(isSaving ? "Saving…" : "Save") { save() }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(isSaving || isScanningImage || !canSave)
                    .help(saveHelp(canSave: canSave))
            }
        }
        .padding(20)
        .frame(width: 460)
        .background {
            if isSnapshot {
                WindowBackdrop(surface: .sheet)
            }
            if isDropTargeted {
                palette.selection.color.opacity(0.42)
            }
        }
        .overlay {
            if isDropTargeted {
                HStack(spacing: 6) {
                    Image(systemName: "photo.badge.plus")
                        .font(.compactControl)
                        .accessibilityHidden(true)
                    Text("Drop image to attach")
                        .font(.compactControl)
                }
                .foregroundStyle(palette.ink.color)
                .padding(.horizontal, 12)
                .frame(height: Metric.controlHeight)
                .background(palette.elevated.color, in: .capsule)
                .shadow(color: .black.opacity(scheme == .dark ? 0.35 : 0.12), radius: 12, y: 4)
                .allowsHitTesting(false)
            }
        }
        .animation(reduceMotion ? nil : Motion.quick, value: isDropTargeted)
        .onDrop(of: ImageIntake.dropContentTypes, isTargeted: $isDropTargeted) { providers in
            handleDrop(providers)
        }
        .onPasteCommand(of: ImageIntake.pasteContentTypes) { _ in
            attachFromPasteboard()
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("New note")
        .onChange(of: model.voiceNotesEnabled) { _, enabled in
            if !enabled { voice.stop() }
        }
        .onChange(of: feedback) { _, message in
            if let message { AccessibilityNotification.Announcement(message).post() }
        }
        .onDisappear {
            voice.stop()
            cancelAndScrubAttachment()
        }
    }

    private func editorSurface(palette: AppPalette, field: RoundedRectangle) -> some View {
        let placeholder: String = if let attachment {
            attachment.normalized.ocr.lines.isEmpty ? "Add a caption to save this picture…" : "Add a caption…"
        } else {
            "Write…"
        }
        return Group {
            if isSnapshot {
                Text(text.isEmpty ? placeholder : text)
                    .font(.readingBody)
                    .foregroundStyle(text.isEmpty ? palette.ink3.color : palette.ink.color)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .padding(.horizontal, 13)
                    .padding(.vertical, 8)
            } else {
                NoteTextEditor(
                    text: $text,
                    isFocused: $editing,
                    inkColor: NSColor(palette.ink.color),
                    onPasteImage: { attachFromPasteboard() },
                    onCancel: { if !isSaving { dismiss() } }
                )
                .padding(4)
                .overlay(alignment: .topLeading) {
                    if text.isEmpty {
                        Text(placeholder)
                            .font(.readingBody)
                            .foregroundStyle(palette.ink3.color)
                            .padding(.horizontal, 13)
                            .padding(.vertical, 10)
                            .allowsHitTesting(false)
                            .accessibilityHidden(true)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: 140)
        .background(palette.surface.color, in: field)
        // No edge at rest; a firm one while typing, so the keyboard's place is plain to see.
        .overlay { field.strokeBorder(palette.ink3.color, lineWidth: 1.5).opacity(editing ? 1 : 0).allowsHitTesting(false) }
    }

    @ViewBuilder
    private func statusRow(palette: AppPalette, feedback: String?) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if isScanningImage {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Scanning image…")
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                }
            } else if isSaving {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Saving…")
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                }
            } else if voice.isListening {
                HStack(spacing: 6) {
                    StatusDot(color: palette.live)
                    Text("Listening on this Mac…")
                        .font(.quiet)
                        .foregroundStyle(palette.ink2.color)
                }
            }
            if let feedback {
                Text(feedback)
                    .font(.control)
                    .foregroundStyle(palette.ink2.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func saveHelp(canSave: Bool) -> String {
        if isScanningImage { return "Scanning image…" }
        if !canSave { return "Write something or attach an image first" }
        return "Save (⌘↩)"
    }

    private func dismiss() {
        voice.stop()
        cancelAndScrubAttachment()
        model.sheet = nil
    }

    private func save() {
        guard !isSaving, !isScanningImage else { return }
        let hasText = !text.allSatisfy(\.isWhitespace)
        guard hasText || attachment != nil else { return }

        voice.stop()
        voice.clearNotice()
        refusal = nil
        isSaving = true

        let pendingAttachment = attachment
        let noteText = text
        Task {
            let outcome: CaptureOutcome
            if let pendingAttachment {
                outcome = await ImageIntake.save(attachment: pendingAttachment, caption: noteText, into: model)
                if outcome.isStored {
                    attachment = nil
                }
            } else {
                outcome = await model.saveNote(noteText)
            }
            isSaving = false
            refusal = outcome.isStored ? nil : outcome.sentence
        }
    }

    private func toggleVoiceDictation() {
        guard model.voiceNotesEnabled, !isSaving else { return }
        refusal = nil
        Task {
            await voice.toggle(
                enabled: model.voiceNotesEnabled,
                isSynthetic: model.isSynthetic,
                currentText: { text },
                onTextUpdate: { updated in text = updated }
            )
        }
    }

    private func attachFromPasteboard() {
        guard !isSaving else { return }
        guard let source = ImageIntake.pasteboardImageSource() else { return }
        beginImageScan(from: source)
    }

    private func handleDrop(_ providers: [NSItemProvider]) -> Bool {
        guard !isSaving else { return false }
        return ImageIntake.loadDropSource(from: providers) { source in
            Task { @MainActor in
                guard let source else {
                    refusal = ImageNormalizerError.unsupportedOrInvalidImage.sentence
                    return
                }
                beginImageScan(from: source)
            }
        }
    }

    private func pickImageFile() {
        guard !isSnapshot, !isSaving else { return }
        let panel = NSOpenPanel()
        panel.allowedContentTypes = ImageIntake.supportedContentTypes
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.resolvesAliases = false
        panel.begin { response in
            guard model.sheet == .note, !isSaving, response == .OK, let url = panel.url else { return }
            let name = url.lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
            beginImageScan(from: .fileURL(url, displayName: name.isEmpty ? "Image" : name))
        }
    }

    private func beginImageScan(from source: ImageIntake.Source) {
        scanGeneration += 1
        let generation = scanGeneration
        scanTask?.cancel()
        attachment?.scrub()
        attachment = nil
        refusal = nil
        voice.clearNotice()
        isScanningImage = true

        scanTask = Task {
            do {
                let normalized = try await ImageIntake.normalize(source: source)
                guard !Task.isCancelled, generation == scanGeneration else {
                    normalized.scrub()
                    return
                }
                guard normalized.normalized.ocr.status == .ok else {
                    normalized.scrub()
                    isScanningImage = false
                    refusal = "Couldn't scan that picture for secrets, so it wasn't attached"
                    return
                }
                attachment = normalized
                isScanningImage = false
            } catch let error as ImageNormalizerError {
                guard !Task.isCancelled, generation == scanGeneration else { return }
                isScanningImage = false
                refusal = error.sentence
            } catch {
                guard !Task.isCancelled, generation == scanGeneration else { return }
                isScanningImage = false
                refusal = ImageNormalizerError.unsupportedOrInvalidImage.sentence
            }
        }
    }

    private func removeAttachment() {
        cancelAndScrubAttachment()
        refusal = nil
    }

    private func cancelAndScrubAttachment() {
        scanGeneration += 1
        scanTask?.cancel()
        scanTask = nil
        isScanningImage = false
        attachment?.scrub()
        attachment = nil
    }
}

/// Compact rounded thumbnail preview of an attached normalized image with filename, dimensions,
/// and a clear remove button. Uses tonal surface contrast with zero divider lines.
private struct AttachmentPreviewRow: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let attachment: ImageIntake.Attachment
    let disabled: Bool
    let onRemove: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let thumbShape = RoundedRectangle(cornerRadius: 6, style: .continuous)
        HStack(spacing: 10) {
            Group {
                if let preview = attachment.normalized.preview {
                    Image(nsImage: preview)
                        .resizable()
                        .interpolation(.high)
                        .aspectRatio(contentMode: .fill)
                } else {
                    Image(systemName: "photo")
                        .font(.rowIcon)
                        .foregroundStyle(palette.ink3.color)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(palette.panel.color)
                }
            }
            .frame(width: 48, height: 36)
            .background(palette.panel.color, in: thumbShape)
            .clipShape(thumbShape)
            .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(attachment.displayName)
                    .font(.compactControl)
                    .foregroundStyle(palette.ink.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(attachment.dimensionLabel)
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .monospacedDigit()
            }

            Spacer(minLength: 8)

            IconButton(title: "Remove image", symbol: "xmark", action: onRemove)
                .disabled(disabled)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(palette.surface.color, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Attached image \(attachment.displayName), \(attachment.dimensionLabel)")
    }
}

/// Quiet microphone toggle shown only when `model.voiceNotesEnabled` is enabled.
private struct VoiceMicButton: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false
    let isListening: Bool
    let isStarting: Bool
    let disabled: Bool
    let action: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let title = isListening ? "Stop dictation" : "Dictate note"
        let fill: Color = isListening ? palette.selection.color : hovered ? palette.hoverFill : .clear
        let ink: Color = isListening ? palette.live.color : hovered ? palette.ink.color : palette.icon.color
        Button(action: action) {
            Label(title, systemImage: isListening ? "mic.fill" : "mic")
                .labelStyle(.iconOnly)
                .font(.control)
                .foregroundStyle(ink)
                .frame(width: Metric.iconButton, height: Metric.iconButton)
                .background(fill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
                .contentShape(.rect)
                .opacity(disabled || isStarting ? 0.45 : 1)
        }
        .buttonStyle(.plain)
        .disabled(disabled || isStarting)
        .onHover { hovered = $0 }
        .help(title)
        .accessibilityLabel(title)
        .accessibilityAddTraits(isListening ? .isSelected : [])
    }
}

/// Plain-text AppKit editor that preserves native text editing and `⌘V` text paste while cleanly
/// intercepting `⌘V` when the clipboard holds an image or image file URL (without any event monitors).
private struct NoteTextEditor: NSViewRepresentable {
    @Binding var text: String
    @Binding var isFocused: Bool
    let inkColor: NSColor
    let onPasteImage: () -> Void
    let onCancel: () -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self)
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSScrollView()
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true

        let textView = NoteNSTextView()
        textView.delegate = context.coordinator
        textView.isRichText = false
        textView.importsGraphics = false
        textView.allowsUndo = true
        textView.drawsBackground = false
        textView.isEditable = true
        textView.isSelectable = true
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        textView.minSize = NSSize(width: 0, height: 120)
        textView.textContainer?.widthTracksTextView = true
        textView.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        textView.textContainerInset = NSSize(width: 4, height: 6)
        textView.font = NSFont.systemFont(ofSize: 13)
        textView.textColor = inkColor
        textView.insertionPointColor = inkColor
        textView.typingAttributes = [
            .font: NSFont.systemFont(ofSize: 13),
            .foregroundColor: inkColor,
        ]
        textView.setAccessibilityLabel("Note")
        // Let dragged image files/representations flow to SwiftUI's sheet-level `.onDrop`.
        textView.unregisterDraggedTypes()

        textView.onPasteImage = { [weak coordinator = context.coordinator] in
            coordinator?.parent.onPasteImage()
        }
        textView.onCancel = { [weak coordinator = context.coordinator] in
            coordinator?.parent.onCancel()
        }
        textView.onFocusChange = { [weak coordinator = context.coordinator] focused in
            coordinator?.setFocused(focused)
        }
        textView.string = text

        scrollView.documentView = textView

        DispatchQueue.main.async {
            textView.window?.makeFirstResponder(textView)
        }
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let textView = scrollView.documentView as? NoteNSTextView else { return }
        textView.textColor = inkColor
        textView.insertionPointColor = inkColor
        textView.typingAttributes = [
            .font: NSFont.systemFont(ofSize: 13),
            .foregroundColor: inkColor,
        ]
        if textView.string != text, !textView.hasMarkedText() {
            textView.undoManager?.removeAllActions()
            textView.string = text
            let end = (text as NSString).length
            textView.setSelectedRange(NSRange(location: end, length: 0))
        }
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: NoteTextEditor

        init(parent: NoteTextEditor) {
            self.parent = parent
        }

        func textDidChange(_ notification: Notification) {
            guard let textView = notification.object as? NSTextView else { return }
            let updated = textView.string
            if parent.text != updated {
                parent.text = updated
            }
        }

        func setFocused(_ focused: Bool) {
            if parent.isFocused != focused {
                DispatchQueue.main.async { [weak self] in
                    self?.parent.isFocused = focused
                }
            }
        }
    }
}

private final class NoteNSTextView: NSTextView {
    var onPasteImage: (() -> Void)?
    var onCancel: (() -> Void)?
    var onFocusChange: ((Bool) -> Void)?

    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(paste(_:)), ImageIntake.pasteboardHasImage() {
            return true
        }
        return super.validateUserInterfaceItem(item)
    }

    override func paste(_ sender: Any?) {
        if ImageIntake.pasteboardHasImage(), let onPasteImage {
            onPasteImage()
            return
        }
        super.paste(sender)
    }

    override func cancelOperation(_ sender: Any?) {
        onCancel?()
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { onFocusChange?(true) }
        return accepted
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned { onFocusChange?(false) }
        return resigned
    }
}
