import FatfishCore
import SwiftUI

/// Fixture times in the fixture's own zone and a fixed locale, so a snapshot reads the same anywhere.
enum Clock {
    private static let locale = Locale(identifier: "en_GB")

    static func time(_ date: Date) -> String {
        var style = Date.FormatStyle.dateTime.hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).locale(locale)
        style.timeZone = SyntheticGalleryData.timeZone
        return date.formatted(style)
    }

    static func day(_ date: Date) -> String {
        var style = Date.FormatStyle.dateTime.weekday(.wide).day().month(.wide).locale(locale)
        style.timeZone = SyntheticGalleryData.timeZone
        return date.formatted(style)
    }
}

/// The timeline: solid and calm under the window's glass toolbar. A row is a time, the apps and what
/// happened. No ranges, no counts.
struct TimelinePane: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.drawnByImageRenderer) private var drawnByImageRenderer
    let moments: [Moment]
    @Binding var selection: Moment.ID?

    var body: some View {
        let palette = AppPalette.of(scheme)
        Group {
            if drawnByImageRenderer {
                rows(palette).frame(maxHeight: .infinity, alignment: .top)
            } else {
                ScrollView { rows(palette) }
            }
        }
        .background(palette.canvas.color)
        .overlay(alignment: .trailing) { palette.line.color.frame(width: 1).ignoresSafeArea() }
    }

    private func rows(_ palette: AppPalette) -> some View {
        LazyVStack(alignment: .leading, spacing: 2) {
            Text(Clock.day(SyntheticGalleryData.day))
                .font(.meta.weight(.medium))
                .foregroundStyle(palette.ink3.color)
                .padding(.horizontal, 12)
                .padding(.bottom, 6)
            ForEach(moments) { moment in
                MomentRow(moment: moment, selected: moment.id == selection, palette: palette)
                    .onTapGesture { selection = moment.id }
            }
            if moments.isEmpty {
                Text("Nothing matches that search.")
                    .font(.ui)
                    .foregroundStyle(palette.ink2.color)
                    .padding(12)
            }
        }
        .padding(12)
    }
}

private struct MomentRow: View {
    let moment: Moment
    let selected: Bool
    let palette: AppPalette
    @State private var hovered = false

    var body: some View {
        HStack(spacing: 12) {
            Text(Clock.time(moment.startedAt))
                .font(.ui.monospacedDigit())
                .foregroundStyle(palette.ink3.color)
            HStack(spacing: -6) {
                ForEach(moment.stackedApps, id: \.self) { app in
                    AppTile(app: app, palette: palette, ring: fill)
                }
            }
            .frame(width: 52, alignment: .leading)
            Text(moment.title)
                .font(.ui)
                .foregroundStyle(palette.ink.color)
                .lineLimit(1)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .frame(height: 44)
        .background(fill, in: .rect(cornerRadius: 8))
        .contentShape(.rect)
        .onHover { hovered = $0 }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    /// The selected row is a grey fill. It has no ring.
    private var fill: Color {
        selected ? palette.selection.color : hovered ? palette.elevated.color : palette.canvas.color
    }
}

/// An invented app's icon: its initial on a grey tile, ringed in the row's colour so a stack reads as separate tiles.
struct AppTile: View {
    let app: AppIdentity
    let palette: AppPalette
    let ring: Color

    var body: some View {
        Text(app.name.prefix(1))
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(palette.icon.color)
            .frame(width: 22, height: 22)
            .background(palette.panel.color, in: .rect(cornerRadius: 6))
            .overlay { RoundedRectangle(cornerRadius: 6).strokeBorder(palette.border.color, lineWidth: 1) }
            .padding(1.5)
            .background(ring, in: .rect(cornerRadius: 7.5))
            .accessibilityLabel(app.name)
    }
}
