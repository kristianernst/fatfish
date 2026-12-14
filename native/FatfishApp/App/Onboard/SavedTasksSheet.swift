import FatfishCore
import FatfishOnboard
import SwiftUI

/// A read-only view over the same links an agent receives. Never start, attach
/// to, or overwrite a draft just to look at a saved task.
struct SavedTasksSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var entries: [SavedTaskEntry] = []
    @State private var selection: SavedTask?
    @State private var loading = true
    @State private var failed = false
    @State private var message: String?
    @State private var revision = 0

    init(preview: SavedTask? = nil) {
        _selection = State(initialValue: preview)
        _loading = State(initialValue: preview == nil)
    }

    private var palette: AppPalette { .of(scheme, contrast: contrast) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                if model.selectedSavedTask != nil {
                    Button { model.selectedSavedTask = nil } label: {
                        Label("All saved tasks", systemImage: "chevron.left").labelStyle(.iconOnly)
                    }
                    .buttonStyle(PillButtonStyle(compact: true)).help("All saved tasks")
                }
                Text(model.selectedSavedTask == nil ? "Saved tasks" : "Saved task")
                    .font(.sheetTitle).accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Done") { dismiss() }.buttonStyle(PillButtonStyle()).keyboardShortcut(.cancelAction)
            }
            Group {
                if loading {
                    ProgressView().controlSize(.small).accessibilityLabel("Loading tasks")
                } else if failed {
                    ContentUnavailableView {
                        Label("Task unavailable", systemImage: "clock")
                    } description: {
                        Text("The task may have expired or been removed from this Mac.")
                    } actions: {
                        Button("Try again") { revision &+= 1 }
                    }
                } else if let selection, model.selectedSavedTask == selection.link {
                    SavedTaskBody(task: selection)
                } else if entries.isEmpty {
                    ContentUnavailableView("No saved tasks", systemImage: "text.bubble",
                                           description: Text("Save a brief after explaining a task to find it here."))
                } else {
                    taskList
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: selection != nil ? .topLeading : .center)
            if let selection, model.selectedSavedTask == selection.link, !loading {
                HStack {
                    Text(message ?? "Links work on this Mac while the brief is saved.")
                        .font(.quiet).foregroundStyle(palette.ink2.color).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Copy brief") { copy(selection, brief: true) }.buttonStyle(PillButtonStyle())
                        .help("Add a heading for an agent and filter private details before copying.")
                    Button { copy(selection, brief: false) } label: { Label("Copy link", systemImage: "link") }
                        .buttonStyle(PillButtonStyle(kind: .primary))
                }
            }
        }
        .foregroundStyle(palette.ink.color)
        .padding(22)
        .frame(width: 580, height: 448)
        .task(id: "\(revision)-\(model.selectedSavedTask?.string ?? "")") { if !isSnapshot { await load() } }
        .onChange(of: model.savedLinkRequests) {
            if let selection, model.selectedSavedTask == selection.link { copy(selection, brief: false) }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            revision &+= 1
        }
        .onDisappear { if !isSnapshot { model.selectedSavedTask = nil } }
    }

    private var taskList: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 6) {
                ForEach(entries) { entry in
                    Button { model.selectedSavedTask = entry.link } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "text.bubble").foregroundStyle(palette.ink2.color)
                            Text(verbatim: entry.title).font(.controlStrong).lineLimit(2).multilineTextAlignment(.leading)
                            Spacer()
                            if let date = try? Date(entry.committedAt, strategy: .iso8601.time(includingFractionalSeconds: true)) {
                                Text(date, style: .date).font(.quiet).foregroundStyle(palette.ink2.color)
                            }
                            Image(systemName: "chevron.right").font(.metaIcon).foregroundStyle(palette.ink2.color)
                        }
                        .padding(12)
                        .background(palette.quietFill, in: RoundedRectangle(cornerRadius: Metric.rowRadius))
                        .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private func load() async {
        let link = model.selectedSavedTask
        loading = true
        failed = false
        selection = nil
        message = nil
        entries = []
        do {
            if let link {
                let task = try await model.onboard.client.bound(to: link).savedTask()
                guard !Task.isCancelled, model.selectedSavedTask == link else { return }
                selection = task
            } else {
                let tasks = try await model.onboard.client.savedTasks()
                guard !Task.isCancelled, model.selectedSavedTask == nil else { return }
                entries = tasks
            }
        } catch {
            guard !Task.isCancelled else { return }
            failed = true
        }
        loading = false
    }

    private func copy(_ saved: SavedTask, brief: Bool) {
        Task {
            let copied = await model.copySavedTask(saved.link, brief: brief)
            guard model.selectedSavedTask == saved.link else { return }
            switch copied {
            case .copied(let feedback): message = feedback
            case .unavailable: selection = nil; failed = true
            case .clipboardError: message = "Couldn’t copy. Try again."
            case .cancelled: break
            }
        }
    }
}

struct SavedTaskBody: View {
    let task: SavedTask
    @Environment(AppModel.self) private var model
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var frame: SavedTask.Frame?
    @State private var image: (id: Int64, value: CGImage)?
    @State private var pictureExpired = false
    @State private var original = false

    var body: some View {
        Group {
            if isSnapshot { content }
            else { ScrollView { content } }
        }
        .task(id: frame?.id) { await loadFrame() }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 14) {
            if !task.frames.isEmpty {
                HStack {
                    Menu {
                        ForEach(task.frames) { option in
                            Button { frame = option } label: { Text(verbatim: option.caption) }
                        }
                    } label: {
                        Label(frame == nil ? "View pictures (\(task.frames.count))" : "Choose another picture", systemImage: "photo")
                    }
                    .menuStyle(.borderlessButton).fixedSize()
                    if frame != nil {
                        Spacer()
                        Button("Hide picture") { frame = nil }.buttonStyle(QuietTextButtonStyle())
                    }
                }
                if let frame {
                    if pictureExpired {
                        Text("This picture is no longer available.").font(.quiet)
                    } else if let image, image.id == frame.id {
                        Image(decorative: image.value, scale: 1).resizable().scaledToFit()
                            .accessibilityLabel(frame.caption)
                            .clipShape(RoundedRectangle(cornerRadius: Metric.rowRadius))
                    } else {
                        ProgressView().controlSize(.small)
                    }
                }
            }
            // Render text verbatim. A copied URL or Markdown image never loads itself.
            if original || task.sections.isEmpty {
                Text(verbatim: task.brief).font(.readingBody).lineSpacing(Metric.bodyLineSpacing)
            } else {
                ForEach(Array(task.sections.enumerated()), id: \.offset) { _, section in
                    VStack(alignment: .leading, spacing: 5) {
                        if let heading = section.heading {
                            Text(verbatim: heading).font(.controlStrong).accessibilityAddTraits(.isHeader)
                        }
                        if !section.text.isEmpty {
                            Text(verbatim: section.text).font(.readingBody).lineSpacing(Metric.bodyLineSpacing)
                        }
                    }
                }
            }
            if !task.sections.isEmpty {
                Button(original ? "Show formatted brief" : "Show original brief") { original.toggle() }
                    .buttonStyle(QuietTextButtonStyle())
            }
        }
        .textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func loadFrame() async {
        image = nil
        pictureExpired = false
        guard let frame else { return }
        let client = model.onboard.client.bound(to: task.link)
        guard let png = try? await client.savedPicture(frame), let decoded = await WalkthroughImage.decode(png),
              !Task.isCancelled, self.frame == frame else {
            if !Task.isCancelled { pictureExpired = true }
            return
        }
        image = (frame.id, decoded)
    }
}
