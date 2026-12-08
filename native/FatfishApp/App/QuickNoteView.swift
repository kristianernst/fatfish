import FatfishCore
import SwiftUI

/// ⌘N: a note, stored as the notes source stores them. No title: the empty field says what it is for.
struct QuickNoteView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var text = ""
    @State private var refusal: String?
    @State private var isSaving = false
    @FocusState private var editing: Bool

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let field = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        let empty = text.allSatisfy(\.isWhitespace)
        VStack(alignment: .leading, spacing: 12) {
            TextEditor(text: $text)
                .font(.readingBody)
                .scrollContentBackground(.hidden)
                .padding(8)
                .background(palette.surface.color, in: field)
                // No edge at rest; a firm one while typing, so the keyboard's place is plain to see.
                .overlay { field.strokeBorder(palette.ink3.color, lineWidth: 1.5).opacity(editing ? 1 : 0).allowsHitTesting(false) }
                .overlay(alignment: .topLeading) {
                    if text.isEmpty {
                        Text("Write…")
                            .font(.readingBody)
                            .foregroundStyle(palette.ink3.color)
                            .padding(.horizontal, 13)
                            .padding(.vertical, 8)
                            .allowsHitTesting(false)
                            .accessibilityHidden(true)
                    }
                }
                .frame(height: 140)
                .focused($editing)
                .accessibilityLabel("Note")
            HStack(spacing: 8) {
                if let refusal { Text(refusal).font(.control).foregroundStyle(palette.ink2.color) }
                Spacer(minLength: 0)
                Button("Cancel") { model.sheet = nil }
                    .buttonStyle(PillButtonStyle())
                    .keyboardShortcut(.cancelAction)
                    .disabled(isSaving)
                Button("Save") {
                    guard !isSaving else { return }
                    isSaving = true
                    Task {
                        let outcome = await model.saveNote(text)
                        isSaving = false
                        refusal = outcome.isStored ? nil : outcome.sentence
                    }
                }
                .buttonStyle(PillButtonStyle(kind: .primary))
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(isSaving || empty)
                .help(empty ? "Write something first" : "Save (⌘↩)")
            }
        }
        .padding(20)
        .frame(width: 460)
        // Live, the sheet's presentation background is the glass; a plate has no sheet, so it draws its own.
        .background { if isSnapshot { WindowBackdrop(surface: .sheet) } }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("New note")
        .onAppear { editing = true }
        .onChange(of: refusal) { _, refusal in
            if let refusal { AccessibilityNotification.Announcement(refusal).post() }
        }
    }
}
