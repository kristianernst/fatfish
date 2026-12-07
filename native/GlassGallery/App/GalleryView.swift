import FatfishCore
import SwiftUI

/// The three glass surfaces in one window: the native toolbar and search field over the solid
/// timeline, and the appshot HUD and the `/onboard` companion floating over a hostile backdrop.
struct GalleryView: View {
    @Environment(GalleryModel.self) private var model

    var body: some View {
        @Bindable var model = model
        let palette = AppPalette.of(model.scheme)
        Group {
            switch model.mode {
            case .gallery: gallery
            case .orbStudio: OrbStudioView()
            }
        }
        .toolbar {
            ToolbarItem(placement: .navigation) {
                Picker("Mode", selection: $model.mode) {
                    ForEach(GalleryModel.Mode.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
            }
            if model.mode == .gallery {
                ToolbarItem(placement: .navigation) { FishMenu(state: $model.fish, palette: palette) }
            }
            ToolbarItemGroup(placement: .primaryAction) {
                Picker("Backdrop", selection: $model.backdrop) {
                    ForEach(Backdrop.allCases) { Text($0.title).tag($0) }
                }
                Picker("Appearance", selection: $model.scheme) {
                    Text("Light").tag(ColorScheme.light)
                    Text("Dark").tag(ColorScheme.dark)
                }
                .pickerStyle(.segmented)
                if model.mode == .gallery {
                    Toggle("Reduce transparency", systemImage: "circle.lefthalf.filled", isOn: $model.solid)
                    Button("Replay appshot HUD", systemImage: "arrow.counterclockwise") {
                        withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { model.replayHUD() }
                    }
                }
            }
        }
        .searchable(text: $model.query, placement: .toolbar, prompt: "Search your work")
        .toolbarBackgroundVisibility(model.solid ? .visible : .automatic, for: .windowToolbar)
        .environment(\.forcesSolid, model.solid)
        .preferredColorScheme(model.scheme)
        .tint(palette.control.color)
        .frame(minWidth: Snapshot.size.width, minHeight: 640)
    }

    @ViewBuilder private var gallery: some View {
        @Bindable var model = model
        HStack(spacing: 0) {
            TimelinePane(moments: model.moments, selection: $model.selectedMoment)
                .frame(width: 380)
            HStack(alignment: .top, spacing: 24) {
                VStack(spacing: 14) {
                    ForEach(model.hud) { preview in
                        AppshotHUD(preview: preview) {
                            withAnimation(.spring(response: 0.3, dampingFraction: 1)) { model.removeHUD(preview.id) }
                        } mask: {
                            model.mask(preview.id)
                        } dismiss: {
                            model.removeHUD(preview.id)
                        }
                        .transition(.scale(scale: 0.9).combined(with: .opacity))
                    }
                }
                .frame(maxWidth: .infinity)
                Companion()
            }
            .padding(28)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .background { BackdropView(backdrop: model.backdrop).ignoresSafeArea() }
        }
    }
}

/// The fish in the toolbar says what capture is doing. The dot is lime while it is live and grey otherwise.
private struct FishMenu: View {
    @Binding var state: FishState
    let palette: AppPalette

    var body: some View {
        Menu {
            Picker("Capture", selection: $state) {
                ForEach(SyntheticGalleryData.fishStates, id: \.self) { Text($0.label).tag($0) }
            }
            .pickerStyle(.inline)
        } label: {
            Label {
                Text(state.label)
            } icon: {
                Image(systemName: "circle.fill")
                    .foregroundStyle(state.usesLiveAccent ? palette.live.color : palette.iconMuted.color)
            }
            .labelStyle(.titleAndIcon)
        }
        .accessibilityLabel("Capture")
        .accessibilityValue(state.label)
    }
}
