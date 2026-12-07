import FatfishCore
import SwiftUI

/// Orb Studio: the three orb calibrations in each state, at macro size in the middle of the stage and
/// at actual size in its corner, where the orb opens into its capsule and sheet. The stage is the
/// chosen backdrop with the screen-edge hue around it.
struct OrbStudioView: View {
    @Environment(GalleryModel.self) private var model

    var body: some View {
        @Bindable var model = model
        HStack(spacing: 0) {
            OrbInspector()
                .frame(width: 252)
            ZStack {
                // The stage meets the window's 16 pt corners on its right, and the inspector on its left.
                DreamyEdgeHue(phase: model.orbPhase, cornerRadii: RectangleCornerRadii(bottomTrailing: 16, topTrailing: 16))
                VStack(spacing: 14) {
                    DreamyOrb(direction: model.orbDirection, phase: model.orbPhase, diameter: 200)
                    HStack(spacing: 6) {
                        Text(model.orbDirection.title).font(.orbBody.weight(.medium))
                        Text(model.orbPhase.label).foregroundStyle(AppPalette.of(model.scheme).quietOnGlass)
                    }
                    .font(.orbBody)
                    .tracking(-0.12)
                    .padding(.horizontal, 12)
                    .frame(height: 26)
                    .glassCapsule()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            // A backdrop lays out taller than the window; as a background it cannot push the stage.
            .background(alignment: .top) { BackdropView(backdrop: model.backdrop) }
            .overlay(alignment: .topTrailing) {
                OrbHUD(direction: model.orbDirection, phase: $model.orbPhase, surface: $model.orbSurface, brief: $model.brief)
                    .padding(.top, 60)
                    .padding(.trailing, 16)
            }
            .clipped()
            .ignoresSafeArea()
        }
    }
}

/// The studio's controls, set like a Linear sidebar: small type, quiet labels, grey selection.
private struct OrbInspector: View {
    @Environment(GalleryModel.self) private var model

    var body: some View {
        @Bindable var model = model
        let palette = AppPalette.of(model.scheme)
        VStack(alignment: .leading, spacing: 18) {
            section("Direction", palette) {
                ForEach(OrbDirection.allCases, id: \.self) { direction in
                    row(selected: model.orbDirection == direction, palette) {
                        model.orbDirection = direction
                    } label: {
                        DreamyOrb(direction: direction, phase: model.orbPhase, diameter: 22)
                        VStack(alignment: .leading, spacing: 1) {
                            Text("\(direction.number)  \(direction.title)").font(.orbBody.weight(.medium))
                            Text(direction.note).font(.orbMeta).foregroundStyle(palette.ink2.color).lineLimit(2)
                        }
                    }
                }
            }
            section("State", palette) {
                ForEach(OrbPhase.allCases, id: \.self) { phase in
                    row(selected: model.orbPhase == phase, palette) {
                        withAnimation(.easeInOut(duration: 0.3)) { model.orbPhase = phase }
                    } label: {
                        Image(systemName: symbol(phase))
                            .font(.orbIcon)
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 22)
                        Text(phase.label).font(.orbBody)
                    }
                }
            }
            section("Surface", palette) {
                Picker("Surface", selection: $model.orbSurface.animation(.spring(response: 0.38, dampingFraction: 0.85))) {
                    ForEach(OrbSurface.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)
            }
            Spacer()
            Text("Click the orb in the corner to open its capsule. Synthetic data only.")
                .font(.orbMeta)
                .foregroundStyle(palette.ink3.color)
        }
        .tracking(-0.12)
        .foregroundStyle(palette.ink.color)
        .padding(14)
        .padding(.top, 50)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(palette.canvas.color)
        .overlay(alignment: .trailing) { palette.border.color.frame(width: 0.5) }
        .ignoresSafeArea()
    }

    private func section(_ title: String, _ palette: AppPalette, @ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(.orbMeta.weight(.medium))
                .foregroundStyle(palette.ink3.color)
                .padding(.horizontal, 8)
                .padding(.bottom, 4)
            content()
        }
    }

    private func row(selected: Bool, _ palette: AppPalette, action: @escaping () -> Void, @ViewBuilder label: () -> some View) -> some View {
        Button(action: action) {
            HStack(spacing: 10) { label() }
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(selected ? palette.selection.color : .clear, in: .rect(cornerRadius: 8))
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func symbol(_ phase: OrbPhase) -> String {
        switch phase {
        case .listening: "waveform"
        case .capturing: "viewfinder"
        case .writing: "pencil.line"
        case .paused: "pause"
        }
    }
}
