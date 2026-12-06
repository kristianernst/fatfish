import FatfishCore
import SwiftUI

/// What the gallery is showing. Every value starts from `SyntheticGalleryData`.
@Observable
final class GalleryModel {
    enum Mode: String, CaseIterable, Identifiable {
        case gallery = "Gallery"
        case orbStudio = "Orb Studio"

        var id: Self { self }
    }

    var mode = Mode.gallery
    var backdrop = Backdrop.whiteDocument
    var scheme = ColorScheme.dark
    var solid = false

    var query = ""
    var selectedMoment: Moment.ID? = SyntheticGalleryData.moments.last?.id
    var fish = FishState.live
    var hud = SyntheticGalleryData.hud
    var brief = SyntheticGalleryData.brief
    var briefApps = Set(SyntheticGalleryData.briefApps)
    var masksSecrets = false

    var orbDirection = OrbDirection.recommended
    var orbPhase = OrbPhase.listening
    var orbSurface = OrbSurface.capsule

    /// Newest first, narrowed by the search field.
    var moments: [Moment] { SyntheticGalleryData.moments.reversed().filter { $0.matches(query) } }

    func removeHUD(_ id: AppshotPreview.ID) { hud.removeAll { $0.id == id } }

    func mask(_ id: AppshotPreview.ID) {
        guard let index = hud.firstIndex(where: { $0.id == id }) else { return }
        hud[index].mask()
    }

    func replayHUD() { hud = SyntheticGalleryData.hud }
}
