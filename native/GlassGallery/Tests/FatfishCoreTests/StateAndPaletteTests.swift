import Foundation
import Testing

@testable import FatfishCore

struct FishStateTests {
    @Test(arguments: SyntheticGalleryData.fishStates)
    func `lime is for live alone`(state: FishState) {
        #expect(state.usesLiveAccent == (state == .live))
        #expect(state.isCapturing == (state == .live))
    }

    @Test func `attention says its reason`() {
        #expect(FishState.attention("Screen recording is off").label == "Screen recording is off")
    }
}

struct AppshotPreviewTests {
    func preview(_ outcome: CaptureOutcome) -> AppshotPreview {
        AppshotPreview(id: "a", app: SyntheticGalleryData.editor, windowTitle: "Window", capturedAt: SyntheticGalleryData.day, outcome: outcome)
    }

    @Test func `a stored appshot can be masked`() {
        var saved = preview(.saved)
        let masked = saved.mask()
        #expect(masked && saved.isMasked)
    }

    @Test(arguments: [CaptureOutcome.noText, .looksLikeSecret, .excludedApp, .permissionNeeded, .failed("write_failed")])
    func `nothing stored, nothing to mask`(outcome: CaptureOutcome) {
        var refused = preview(outcome)
        let masked = refused.mask()
        #expect(!masked && !refused.isMasked)
    }
}

struct AppPaletteTests {
    /// Every stored token by name, so a token added later is checked too.
    static func tokens(_ palette: AppPalette) -> [(name: String, color: RGB)] {
        Mirror(reflecting: palette).children.compactMap { child in
            guard let name = child.label, let color = child.value as? RGB else { return nil }
            return (name, color)
        }
    }

    @Test func `dark live is the lime token`() {
        #expect(AppPalette.dark.live == RGB(0xB8CC7A))
    }

    @Test(arguments: [AppPalette.dark, .light])
    func `every token but live is a cool grey or steel, never a blue`(palette: AppPalette) {
        let tokens = Self.tokens(palette)
        #expect(tokens.count == 15)
        for (name, color) in tokens where name != "live" {
            #expect(color != palette.live, "\(name) is lime")
            #expect(color.red <= color.green && color.green <= color.blue, "\(name) is warm")
            #expect(color.blue - color.red <= 16, "\(name) is saturated")
        }
    }

    @Test func `the selected row is a grey fill`() {
        #expect(AppPalette.dark.selection == RGB(0x2A3036))
        #expect(AppPalette.light.selection == AppPalette.light.panel)
    }

    @Test func `ink sits on the far side of the canvas in both schemes`() {
        #expect(AppPalette.dark.ink.red > AppPalette.dark.canvas.red)
        #expect(AppPalette.light.ink.red < AppPalette.light.canvas.red)
    }

    @Test func `a colour keeps its three channels`() {
        let steel = RGB(0xA8B0B8)
        #expect((steel.red, steel.green, steel.blue) == (0xA8, 0xB0, 0xB8))
        #expect(RGB(0xFF00_0000 | 0x343C44) == RGB(0x343C44))
    }
}

struct SyntheticGalleryDataTests {
    @Test func `every app is invented`() {
        let apps = SyntheticGalleryData.moments.flatMap(\.apps) + SyntheticGalleryData.hud.map(\.app) + SyntheticGalleryData.briefApps
        #expect(apps.allSatisfy { $0.bundleID.hasPrefix("example.fatfish.") })
    }

    @Test func `every time is on the fixture day, so a snapshot never depends on the clock`() {
        let times = SyntheticGalleryData.moments.flatMap(\.items).map(\.capturedAt) + SyntheticGalleryData.hud.map(\.capturedAt)
        let day = SyntheticGalleryData.day ..< SyntheticGalleryData.day.addingTimeInterval(8 * 3600)
        #expect(times.allSatisfy(day.contains))
    }

    @Test func `the timeline is newest last and its ids are unique`() {
        let moments = SyntheticGalleryData.moments
        #expect(moments.map(\.startedAt) == moments.map(\.startedAt).sorted())
        #expect(Set(moments.map(\.id)).count == moments.count)
        #expect(Set(moments.flatMap(\.items).map(\.id)).count == moments.flatMap(\.items).count)
    }

    @Test func `one row has more apps than it may stack`() {
        #expect(SyntheticGalleryData.moments.contains { $0.apps.count > Moment.maxStackedApps })
        #expect(SyntheticGalleryData.moments.allSatisfy { $0.stackedApps.count <= Moment.maxStackedApps })
    }

    @Test func `the HUD shows saved, a secret and an excluded app`() {
        #expect(SyntheticGalleryData.hud.map(\.outcome) == [.saved, .looksLikeSecret, .excludedApp])
    }

    @Test func `the brief carries both provenances and is not ready`() {
        let brief = SyntheticGalleryData.brief
        #expect(Set(brief.sentences.map(\.provenance)) == [.confirmed, .unconfirmed])
        #expect(!brief.isReady)
    }
}
