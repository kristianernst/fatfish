import FatfishCore
import SwiftUI

/// A suggestion stays local until the person selects its excerpts. The
/// dialog previews the very same text that will be placed in the brief.
struct RelatedWorkPicker: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let suggestions: [WorkSuggestion]
    @State private var skipped = Set<WorkSuggestion.ID>()
    @State private var reviewing: WorkSuggestion?

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        if let suggestion = suggestions.first(where: { !skipped.contains($0.id) }) {
            VStack(alignment: .leading, spacing: 7) {
                HStack {
                    SectionLabel(text: "Is this the task?", inset: 0)
                    Spacer()
                    IconStack(items: Array(suggestion.moments.flatMap(\.leadItems).prefix(3)), ring: palette.surface.color)
                        .frame(width: IconStack.width(Metric.icon))
                        .accessibilityHidden(true)
                }
                Text(verbatim: suggestion.title)
                    .font(.controlStrong)
                    .foregroundStyle(palette.ink.color)
                    .lineLimit(2)
                Text(verbatim: suggestion.summary)
                    .font(.quiet)
                    .foregroundStyle(palette.ink2.color)
                    .lineLimit(3)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 12) {
                    Button("Review work") { reviewing = suggestion }
                        .buttonStyle(PillButtonStyle(compact: true))
                    Button("Something else") {
                        withAnimation(reduceMotion ? Motion.reduced : Motion.quick) { _ = skipped.insert(suggestion.id) }
                    }
                    .buttonStyle(.plain)
                    .font(.compactControl)
                    .foregroundStyle(palette.ink2.color)
                }
                .disabled(model.onboard.isBusy)
            }
            .sheet(item: $reviewing) { choice in
                ReviewRelatedWork(suggestion: choice) { moments in
                    for moment in moments { model.onboard.attachRecentMoment(moment) }
                    skipped.formUnion(suggestions.map(\.id))
                }
            }
        }
    }
}

private struct ReviewRelatedWork: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let suggestion: WorkSuggestion
    let add: ([Moment]) -> Void
    @State private var omitted = Set<Moment.ID>()

    private var available: [Moment] {
        var seen = Set<String>()
        return suggestion.moments.filter { moment in
            guard !model.onboard.attachedRecentIDs.contains(moment.id),
                let excerpt = TaskBrief.excerpt(from: moment) else { return false }
            return seen.insert(excerpt.text).inserted
        }
    }

    var body: some View {
        let candidates = available
        let selected = candidates.filter { !omitted.contains($0.id) }
        VStack(alignment: .leading, spacing: 14) {
            Text(verbatim: suggestion.title).font(.title2.bold()).lineLimit(2)
            Text("Add these excerpts as notes. Pictures and full conversations stay out of the brief.")
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if candidates.isEmpty { Text("Already in your brief.").foregroundStyle(.secondary) }
                    ForEach(candidates) { moment in
                        Toggle(isOn: Binding(
                            get: { !omitted.contains(moment.id) },
                            set: { if $0 { omitted.remove(moment.id) } else { omitted.insert(moment.id) } }
                        )) {
                            Text(verbatim: TaskBrief.excerpt(from: moment)?.text ?? "")
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .toggleStyle(.checkbox)
                    }
                }
                .padding(3)
            }
            .frame(maxHeight: 275)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(selected.count == 1 ? "Add excerpt" : "Add \(selected.count) excerpts") {
                    add(selected)
                    dismiss()
                }
                .disabled(selected.isEmpty || model.onboard.isBusy || model.onboard.flow.capture != .waiting)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 475)
    }
}
