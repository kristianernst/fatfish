import FatfishCore
import SwiftUI

/// ⌘N: a note, stored as the notes source stores them.
struct QuickNoteView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @State private var text = ""
    @State private var refusal: String?
    @State private var isSaving = false
    @FocusState private var editing: Bool

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 12) {
            Text("New note").font(.sheetTitle).foregroundStyle(palette.ink.color)
            TextEditor(text: $text)
                .font(.readingBody)
                .scrollContentBackground(.hidden)
                .padding(8)
                .background(palette.canvas.color, in: .rect(cornerRadius: Metric.rowRadius))
                .overlay { RoundedRectangle(cornerRadius: Metric.rowRadius).strokeBorder(palette.border.color, lineWidth: 1) }
                .frame(height: 140)
                .focused($editing)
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
                .disabled(isSaving || text.allSatisfy(\.isWhitespace))
            }
        }
        .padding(20)
        .frame(width: 460)
        .background(palette.elevated.color)
        .onAppear { editing = true }
    }
}
