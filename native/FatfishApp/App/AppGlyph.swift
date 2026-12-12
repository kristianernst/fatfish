import AppKit
import FatfishCore
import SwiftUI

/// Loads authentic, official full-color brand icons bundled under `AppIcons/<slug>.png`
/// (rendered at crisp 64x64 Retina from official MIT/CC0 SVGs). Never draws fake app logos.
@MainActor
enum OfficialBrandIcon {
    private static var cache: [String: NSImage] = [:]

    static func image(for glyph: SupportedAppGlyph) -> NSImage? {
        guard let slug = glyph.bundledIconName else { return nil }
        if let cached = cache[slug] {
            return cached
        }
        guard let url = Bundle.main.url(forResource: slug, withExtension: "png", subdirectory: "AppIcons"),
            let image = NSImage(contentsOf: url)
        else {
            return nil
        }
        image.size = NSSize(width: 32, height: 32)
        cache[slug] = image
        return image
    }
}

/// Renders an official full-color brand icon when available for `glyph`, or an honest native
/// SF Symbol for generic concepts (`Windows`, `Notes`, `Shell`, etc.).
struct AppGlyphView: View {
    let glyph: SupportedAppGlyph
    var side: CGFloat = 15

    var body: some View {
        Group {
            if let brandImage = OfficialBrandIcon.image(for: glyph) {
                Image(nsImage: brandImage)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFit()
            } else {
                Image(systemName: glyph.fallbackSymbol)
                    .resizable()
                    .scaledToFit()
                    .padding(side * 0.06)
            }
        }
        .frame(width: side, height: side)
    }
}
