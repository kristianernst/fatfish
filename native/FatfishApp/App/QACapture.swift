import AppKit
import FatfishCore
import SwiftUI

/// `--qa-dir <dir>`: exercises real AppKit `NSWindow` + `NSHostingController` sizing invariants
/// and writes high-DPI screenshots of every critical layout state (empty timeline, minimum window
/// size, search no-matches, Settings sheet inside both default and minimum windows, all four
/// Settings tabs, and First-Run Setup at minimum height) using strictly synthetic data.
@MainActor
enum QACapture {
    static func run(to directory: URL) async -> Int32 {
        let model = AppModel(options: .current)
        await model.refresh()

        // A mixed legacy installation stays mixed until the person acts. Exercise both
        // choices on a separate synthetic backend so the normal plates keep their fixtures.
        let setup = AppModel(options: .current)
        await setup.refresh()
        guard setup.isSynthetic, setup.hasPartialCapture, !setup.autoCaptureEnabled else {
            print("QA FAIL: opening the app changed existing capture settings")
            return 1
        }
        setup.setupStep = .sources
        await setup.finishSetup(capture: true)
        guard setup.setupStep == nil, setup.captureOn, !setup.hasPartialCapture,
            setup.autoCaptureEnabled, setup.source(.window).imagesEnabled
        else {
            print("QA FAIL: setup did not enable all capture")
            return 1
        }
        setup.setWindowsPaused(true)
        guard setup.captureMenuState.canPause, setup.isAutoCapturePaused, setup.captureOn,
            setup.source(.transcript).isOn else {
            print("QA FAIL: window pause changed other capture sources")
            return 1
        }
        setup.setWindowsPaused(false)
        guard !setup.isAutoCapturePaused else {
            print("QA FAIL: window capture did not resume")
            return 1
        }
        setup.setWindowsPaused(true)
        guard await setup.setAllCapture(false), !setup.captureOn, !setup.autoCaptureEnabled,
            !setup.isAutoCapturePaused, !setup.captureMenuState.canPause,
            Feeder.allCases.allSatisfy({ setup.source($0).state == .off })
        else {
            print("QA FAIL: capture switch left a source on")
            return 1
        }
        setup.setupStep = .sources
        await setup.finishSetup(capture: false)
        guard setup.setupStep == nil, !setup.captureOn else {
            print("QA FAIL: finishing with capture off started collection")
            return 1
        }

        // Use the fake recorder for both inputs. Lock, sleep and privacy holds
        // leave the orb accessible without suggesting the screen is still shared.
        let walkthrough = setup.onboard
        guard walkthrough.isSynthetic else { return 1 }
        walkthrough.open(recentWork: [])
        await walkthrough.shareFrontWindow()
        await walkthrough.toggleMic()
        guard walkthrough.showsCaptureGlow, walkthrough.isMicOn, walkthrough.sharing != nil else {
            print("QA FAIL: the synthetic walkthrough failed to start")
            return 1
        }
        walkthrough.gateNotice = .privacyHold
        guard !walkthrough.showsCaptureGlow, walkthrough.heldForPrivacy, walkthrough.flow.showsHUD else {
            print("QA FAIL: privacy hold did not hide the capture glow")
            return 1
        }
        walkthrough.gateNotice = nil
        walkthrough.desktopInterrupted()
        walkthrough.desktopInterrupted()
        guard walkthrough.flow.capture == .paused, !walkthrough.showsCaptureGlow, walkthrough.flow.showsHUD else {
            print("QA FAIL: repeated desktop interruptions resumed capture")
            return 1
        }
        walkthrough.togglePause()
        guard walkthrough.showsCaptureGlow, walkthrough.flow.isListening else {
            print("QA FAIL: explicit resume did not restore the walkthrough")
            return 1
        }
        await walkthrough.stopAndReview()
        guard !walkthrough.flow.showsHUD, !walkthrough.showsCaptureGlow, walkthrough.review != nil else {
            print("QA FAIL: walkthrough did not finish in review")
            return 1
        }
        walkthrough.shutdown()

        // 1. Assert live AppKit NSWindow geometry invariants on the real production window builder
        //    (catches the 804x706 shrink bug and the 780pt Settings-taller-than-window overflow bug).
        let (window, sizingOptions) = makeTimelineWindow(model: model)
        window.layoutIfNeeded()
        defer { window.close() }

        guard sizingOptions.isEmpty else {
            print("QA FAIL: NSHostingController.sizingOptions must be [] so SwiftUI cannot shrink the initial window")
            return 1
        }
        let contentSize = window.contentView?.bounds.size ?? .zero
        guard Int(contentSize.width.rounded()) == Int(Metric.window.width),
            Int(contentSize.height.rounded()) == Int(Metric.window.height)
        else {
            print("QA FAIL: initial NSWindow content size \(contentSize) != expected \(Metric.window)")
            return 1
        }
        guard Metric.sheet.width <= Metric.minWindow.width - 40,
            Metric.sheet.height <= Metric.minWindow.height - Metric.toolbarHeight - 16
        else {
            print("QA FAIL: Settings sheet \(Metric.sheet) must fit under toolbar in minWindow \(Metric.minWindow)")
            return 1
        }
        guard window.titleVisibility == .hidden else {
            print("QA FAIL: window titleVisibility must be .hidden to prevent unified toolbar collisions")
            return 1
        }

        // Verify the reading-pane NSScrollView expands to the full right edge on wide windows so the
        // scrollbar never floats mid-window and scrollwheel events work across the entire pane.
        let wideSize = NSSize(width: 1440, height: 900)
        window.setContentSize(wideSize)
        window.layoutIfNeeded()
        if let root = window.contentView {
            let maxScrollWidth = scrollViews(in: root).map(\.frame.width).max() ?? 0
            let expectedReadingWidth = wideSize.width - Metric.timelineWidth
            guard maxScrollWidth >= expectedReadingWidth - 4 else {
                print("QA FAIL: reading NSScrollView width \(maxScrollWidth) < expected full pane width \(expectedReadingWidth) at \(wideSize)")
                return 1
            }
        }
        window.setContentSize(Metric.window)
        window.layoutIfNeeded()

        // Verify tab routing invariants and default-off voice dictation opt-in.
        guard !model.voiceNotesEnabled else {
            print("QA FAIL: voiceNotesEnabled must default to false")
            return 1
        }
        model.openSettings(.updates)
        guard model.sheet == .settings, model.settingsTab == .updates else {
            print("QA FAIL: openSettings(.updates) failed to select updates tab")
            return 1
        }
        model.sheet = nil

        // Verify Pictures scope filter, single-row ScopeBar fit inside timeline rail, and wide-window scroll width.
        model.query = ""
        model.scope = .pictures
        // Let TimelineWindowView's `.task(id:)` observe the scope change before refreshing so its
        // concurrent task cannot supersede this refreshGeneration mid-flight.
        await Task.yield()
        await model.refreshTimeline()
        window.layoutIfNeeded()
        guard model.isFiltered, !model.sections.isEmpty else {
            print("QA FAIL: Pictures scope returned empty synthetic timeline")
            return 1
        }
        let pictureItems = model.moments.flatMap(\.items)
        guard !pictureItems.isEmpty, pictureItems.allSatisfy(\.hasImage) else {
            print("QA FAIL: Pictures scope included items without hasImage == true: \(pictureItems.map { "\($0.id):\($0.hasImage)" })")
            return 1
        }
        // Reserve room for the traffic lights even with the narrowest sidebar.
        var initialSize: CGSize?
        for scope in SearchScope.allCases {
            let size = NSHostingView(rootView: ScopeBar(selection: .constant(scope))).fittingSize
            guard size.width > 0, size.width + 100 <= Metric.minTimelineWidth,
                size.height <= Metric.toolbarHeight, size == (initialSize ?? size)
            else {
                print("QA FAIL: \(scope.label) changes toolbar geometry or overflows: \(size)")
                return 1
            }
            initialSize = size
        }
        window.setContentSize(Metric.minWindow)
        window.layoutIfNeeded()
        guard let zoom = window.standardWindowButton(.zoomButton),
            let control = window.toolbar?.visibleItems?.compactMap(\.view).first,
            control.bounds.size == initialSize
        else {
            print("QA FAIL: missing or compressed timeline filters at minimum width")
            return 1
        }
        let filterFrame = control.convert(control.bounds, to: nil)
        let zoomFrame = zoom.convert(zoom.bounds, to: nil)
        guard filterFrame.minX > zoomFrame.maxX, filterFrame.maxX <= Metric.minTimelineWidth else {
            print("QA FAIL: toolbar filters \(filterFrame) must fit between \(zoomFrame) and the sidebar edge")
            return 1
        }
        // Verify resizable sidebar clamping stays safe across min, default, and wide windows.
        guard Metric.clampedTimelineWidth(120, windowWidth: Metric.minWindow.width) == Metric.minTimelineWidth,
            Metric.clampedTimelineWidth(600, windowWidth: Metric.minWindow.width) == Metric.minWindow.width - Metric.minReadingWidth,
            Metric.clampedTimelineWidth(600, windowWidth: Metric.window.width) == Metric.maxTimelineWidth,
            Metric.clampedTimelineWidth(Metric.timelineWidth, windowWidth: Metric.window.width) == Metric.timelineWidth
        else {
            print("QA FAIL: sidebar width clamping invariants failed")
            return 1
        }
        window.setContentSize(wideSize)
        window.layoutIfNeeded()
        if let root = window.contentView {
            let maxScrollWidth = scrollViews(in: root).map(\.frame.width).max() ?? 0
            let expectedReadingWidth = wideSize.width - Metric.timelineWidth
            guard maxScrollWidth >= expectedReadingWidth - 4 else {
                print("QA FAIL: Pictures reading NSScrollView width \(maxScrollWidth) < expected \(expectedReadingWidth)")
                return 1
            }
        }
        window.setContentSize(Metric.window)
        window.layoutIfNeeded()

        // Verify ReadingColumn near-duplicate grouping collapses duplicates without blanking a moment.
        let sampleBase = MomentItem(
            id: "qa-base", kind: .appshot, app: AppIdentity(name: "Design"), title: "Base",
            capturedAt: SyntheticFatfishData.now, hasImage: true)
        let sampleDup1 = MomentItem(
            id: "qa-dup-1", kind: .appshot, app: AppIdentity(name: "Design"), title: "Dup 1",
            capturedAt: SyntheticFatfishData.now.addingTimeInterval(5), hasImage: true, nearDuplicateOf: "qa-base")
        let sampleDup2 = MomentItem(
            id: "qa-dup-2", kind: .appshot, app: AppIdentity(name: "Design"), title: "Dup 2",
            capturedAt: SyntheticFatfishData.now.addingTimeInterval(10), hasImage: true, nearDuplicateOf: "qa-dup-1")
        let groupedWithRoot = ReadingEntry.grouped([sampleDup2, sampleDup1, sampleBase])
        guard groupedWithRoot.count == 1, groupedWithRoot[0].hiddenItems.count == 2 else {
            print("QA FAIL: near-duplicate grouping failed to collapse duplicates under canonical item")
            return 1
        }
        let groupedAllDups = ReadingEntry.grouped([sampleDup2, sampleDup1])
        guard groupedAllDups.count == 1, groupedAllDups[0].hiddenItems.count == 1 else {
            print("QA FAIL: all-near-duplicate moment must keep lead item visible and collapse remaining duplicates")
            return 1
        }

        // Verify Lightbox state, separated text groups, similar hits, zoom math, and zero-overlap layout metrics.
        await Snapshot.openSyntheticLightbox(model: model, itemID: "i3", scheme: .dark)
        guard model.lightboxItem?.id == "i3", model.lightboxPicture != nil else {
            print("QA FAIL: Lightbox failed to open synthetic item i3 with decoded picture")
            return 1
        }
        let lightboxSections = LightboxTextSections.split(model.lightboxText ?? "")
        guard !lightboxSections.fromApp.isEmpty, !lightboxSections.fromPicture.isEmpty else {
            print("QA FAIL: Lightbox failed to split From the app and Seen in the picture groups for i3")
            return 1
        }
        guard model.lightboxSimilar.map(\.item.id) == ["i11", "i4"] else {
            print("QA FAIL: Lightbox similar strip expected [i11, i4], got \(model.lightboxSimilar.map(\.item.id))")
            return 1
        }
        for windowSize in [Metric.minWindow, Metric.window, CGSize(width: 1440, height: 900)] {
            let sidebarWidth = Metric.clampedTimelineWidth(Metric.timelineWidth, windowWidth: windowSize.width)
            let detailArea = CGSize(
                width: windowSize.width - sidebarWidth,
                height: windowSize.height - Metric.toolbarHeight
            )
            let layout = LightboxLayout.metrics(for: detailArea)
            guard layout.leftPaneWidth >= 260,
                layout.rightPaneWidth >= LightboxLayout.minRightPaneWidth,
                abs((layout.leftPaneWidth + layout.rightPaneWidth) - layout.cardWidth) < 0.5,
                layout.cardWidth <= detailArea.width - LightboxLayout.outerPadding * 2 + 0.5,
                layout.cardHeight <= detailArea.height - LightboxLayout.outerPadding * 2 + 0.5
            else {
                print("QA FAIL: Lightbox layout metrics invalid for \(windowSize): \(layout)")
                return 1
            }
            window.setContentSize(windowSize)
            window.layoutIfNeeded()
        }
        let converted = ZoomableImageView.swiftUIRect(
            fromVisionBox: CGRect(x: 0.1, y: 0.2, width: 0.3, height: 0.1),
            in: CGSize(width: 1000, height: 500))
        guard abs(converted.minX - 100) < 0.5, abs(converted.minY - 350) < 0.5,
            abs(converted.width - 300) < 0.5, abs(converted.height - 50) < 0.5
        else {
            print("QA FAIL: Vision-to-SwiftUI highlight box conversion mismatch: \(converted)")
            return 1
        }
        let fittedAtOne = ZoomableImageView.fittedImageSize(aspectRatio: 16.0 / 10.0, in: CGSize(width: 680, height: 520))
        let clampedAtOne = ZoomableImageView.clampedOffset(
            CGSize(width: 120, height: -80),
            scale: 1.0,
            fittedSize: fittedAtOne,
            viewportSize: CGSize(width: 680, height: 520))
        guard clampedAtOne == .zero,
            ZoomableImageView.clampZoom(0.2) == ZoomableImageView.minZoom,
            ZoomableImageView.clampZoom(12.0) == ZoomableImageView.maxZoom
        else {
            print("QA FAIL: ZoomableImageView zoom clamping invariants failed")
            return 1
        }
        model.closeLightbox()
        guard model.lightboxItem == nil, model.lightboxPicture == nil, model.lightboxSimilar.isEmpty else {
            print("QA FAIL: closeLightbox did not clear lightbox state")
            return 1
        }

        // Verify Liquid Glass context menu placement clamping, submenu left-flip near right edge,
        // and multi-app filter state transitions.
        let rightEdgePlacement = MenuPlacement.compute(
            anchor: CGPoint(x: 980, y: 600),
            containerSize: Metric.window,
            primarySize: CGSize(width: Metric.menuWidth, height: 340),
            submenuSize: CGSize(width: Metric.submenuWidth, height: 280),
            submenuRowMidY: 60
        )
        guard rightEdgePlacement.primaryOrigin.x + Metric.menuWidth <= Metric.window.width - MenuPlacement.margin + 1,
            rightEdgePlacement.primaryOrigin.y + 340 <= Metric.window.height - MenuPlacement.margin + 1,
            let flippedSub = rightEdgePlacement.submenuOrigin,
            flippedSub.x < rightEdgePlacement.primaryOrigin.x,
            flippedSub.x >= MenuPlacement.margin
        else {
            print("QA FAIL: MenuPlacement right-edge clamp/flip invariant failed: \(rightEdgePlacement)")
            return 1
        }
        model.clearSearch()
        await Task.yield()
        await model.refreshTimeline()
        if let firstMoment = model.moments.first, let firstItem = firstMoment.items.first {
            model.openMomentMenu(firstMoment, at: CGPoint(x: 240, y: 120))
            guard model.activeMenu?.target == .moment(firstMoment) else {
                print("QA FAIL: openMomentMenu did not set activeMenu")
                return 1
            }
            model.openCaptureMenu(firstItem, surface: .image(inLightbox: false), at: CGPoint(x: 520, y: 200))
            guard model.activeMenu?.target == .capture(firstItem, surface: .image(inLightbox: false)) else {
                print("QA FAIL: openCaptureMenu (.image) did not set activeMenu")
                return 1
            }
            model.openCaptureMenu(firstItem, surface: .text(inLightbox: true, screenTextOnly: true), at: CGPoint(x: 780, y: 260))
            guard model.activeMenu?.target == .capture(firstItem, surface: .text(inLightbox: true, screenTextOnly: true)) else {
                print("QA FAIL: openCaptureMenu (.text) did not set activeMenu")
                return 1
            }
            model.openSourcesDropdown()
            guard model.activeMenu?.target == .sourcesDropdown else {
                print("QA FAIL: openSourcesDropdown did not set activeMenu")
                return 1
            }
            model.dismissMenu()
            guard model.activeMenu == nil else {
                print("QA FAIL: dismissMenu did not clear activeMenu")
                return 1
            }
            model.toggleAppFilter(firstItem.appFilterKey, displayName: firstItem.appFilterDisplayName)
            guard model.isFiltered, !model.displayedSections.isEmpty else {
                print("QA FAIL: toggleAppFilter did not filter displayedSections cleanly")
                return 1
            }
            model.clearAppFilters()
            guard model.selectedAppFilters.isEmpty else {
                print("QA FAIL: clearAppFilters did not clear selectedAppFilters")
                return 1
            }
            if let itemURL = URL(string: FatfishLink.forItem(firstItem)) {
                await model.openFatfishURL(itemURL)
                guard model.selection == firstMoment.id, model.itemSelection == firstItem.id else {
                    print("QA FAIL: openFatfishURL did not focus target moment/item")
                    return 1
                }
                model.closeLightbox()
                model.inspect(nil)
            }
        }
        window.setContentSize(Metric.window)
        window.layoutIfNeeded()
        // Close the live NSWindow before offscreen plate rendering so TimelineWindowView's `.task(id:)`
        // cannot race with synthetic `before` state mutations during `Snapshot.render`.
        window.contentViewController = nil
        window.close()

        // 2. Render every critical layout at real window dimensions for visual QA inspection.
        let nextRelease = ReleaseUpdate(version: AppVersion(major: 0, minor: 3, patch: 5)!)
        let minSetup = AnyView(FirstRunSetupView().frame(width: Metric.minWindow.width, height: Metric.minWindow.height))

        func both(
            _ prefix: String, size: CGSize, view: AnyView, before: @escaping () async -> Void
        ) -> [Snapshot.RenderCase] {
            [
                Snapshot.RenderCase(name: "\(prefix)-dark", scheme: .dark, expectedSize: size, view: view, before: before),
                Snapshot.RenderCase(name: "\(prefix)-light", scheme: .light, expectedSize: size, view: view, before: before),
            ]
        }

        let cases: [Snapshot.RenderCase] =
            both("01-empty-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.clearSearch()
                model.setSyntheticEmptyTimeline()
            }
            + [Snapshot.RenderCase(name: "02-empty-820x520-dark", scheme: .dark, expectedSize: Metric.minWindow, view: AnyView(WindowStandIn(size: Metric.minWindow))) {
                model.clearSearch()
                model.setSyntheticEmptyTimeline()
            }]
            + both("03-search-no-matches-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.query = "nonexistent-query-term"
                model.setSyntheticEmptyTimeline()
            }
            + both("04-populated-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.clearSearch()
                await model.refresh()
                model.setSyntheticUpdateState(.available(nextRelease))
            }
            + both("04a-permission-820x520", size: Metric.minWindow, view: AnyView(
                WindowStandIn(size: Metric.minWindow).overlay(alignment: .bottom) {
                    PermissionToast(message: CaptureOutcome.permissionNeeded.sentence, dismiss: {})
                        .padding(.bottom, 18)
                }
            )) {
                model.scope = .appshots
                await model.refreshTimeline()
            }
            + both("05-settings-in-window-1080x720", size: Metric.window, view: AnyView(WindowWithSheetStandIn(size: Metric.window))) {
                model.clearSearch()
                await model.refreshTimeline()
                model.settingsTab = .sources
            }
            + both("06-settings-in-window-820x520", size: Metric.minWindow, view: AnyView(WindowWithSheetStandIn(size: Metric.minWindow))) {
                model.settingsTab = .permissions
            }
            + both("07-settings-tab-updates-available", size: Metric.window, view: AnyView(WindowWithSheetStandIn(size: Metric.window))) {
                model.settingsTab = .updates
                model.setSyntheticUpdateState(.available(nextRelease))
            }
            + [Snapshot.RenderCase(name: "08-settings-tab-updates-idle-dark", scheme: .dark, expectedSize: Metric.window, view: AnyView(WindowWithSheetStandIn(size: Metric.window))) {
                model.settingsTab = .updates
                model.setSyntheticUpdateState(.idle)
            }]
            + both("09-settings-tab-data-confirm", size: Metric.window, view: AnyView(WindowWithSheetStandIn(size: Metric.window))) {
                model.settingsTab = .data
                await model.previewForget()
                model.confirmForget(immediate: true)
            }
            + both("10-setup-permissions-820x520", size: Metric.minWindow, view: minSetup) {
                model.cancelForget()
                model.setupStep = .permissions
            }
            + both("11-setup-sources-820x520", size: Metric.minWindow, view: minSetup) {
                model.setupStep = .sources
            }
            + both("12-setup-journal-820x520", size: Metric.minWindow, view: minSetup) {
                model.setupStep = .journal
            }
            + both("13-settings-sources-820x520", size: Metric.minWindow, view: AnyView(WindowWithSheetStandIn(size: Metric.minWindow))) {
                model.setupStep = nil
                await model.setAllCapture(true)
                model.settingsTab = .sources
            }
            + both("13a-capture-menu-820x520", size: Metric.minWindow, view: AnyView(
                WindowStandIn(size: Metric.minWindow)
                    .overlay { LiquidGlassMenuHost().padding(.top, Metric.toolbarHeight) }
            )) {
                model.openSourcesDropdown()
            }
            + both("14-pictures-scope-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.dismissMenu()
                model.closeLightbox()
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
            }
            + both("15-pictures-empty-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.closeLightbox()
                model.query = ""
                model.scope = .pictures
                model.setSyntheticEmptyTimeline()
            }
            + [
                Snapshot.RenderCase(name: "16-lightbox-1080x720-dark", scheme: .dark, expectedSize: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                    model.query = ""
                    model.scope = .pictures
                    await model.refreshTimeline()
                    await Snapshot.openSyntheticLightbox(model: model, itemID: "i3", scheme: .dark)
                },
                Snapshot.RenderCase(name: "16-lightbox-1080x720-light", scheme: .light, expectedSize: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                    model.query = ""
                    model.scope = .pictures
                    await model.refreshTimeline()
                    await Snapshot.openSyntheticLightbox(model: model, itemID: "i3", scheme: .light)
                },
                Snapshot.RenderCase(name: "17-lightbox-820x520-dark", scheme: .dark, expectedSize: Metric.minWindow, view: AnyView(WindowStandIn(size: Metric.minWindow))) {
                    model.query = ""
                    model.scope = .pictures
                    await model.refreshTimeline()
                    await Snapshot.openSyntheticLightbox(model: model, itemID: "i3", scheme: .dark)
                },
                Snapshot.RenderCase(name: "17-lightbox-820x520-light", scheme: .light, expectedSize: Metric.minWindow, view: AnyView(WindowStandIn(size: Metric.minWindow))) {
                    model.query = ""
                    model.scope = .pictures
                    await model.refreshTimeline()
                    await Snapshot.openSyntheticLightbox(model: model, itemID: "i3", scheme: .light)
                },
                Snapshot.RenderCase(name: "18-quicknote-image-1080x720-dark", scheme: .dark, expectedSize: Metric.window, view: AnyView(WindowWithQuickNoteStandIn(size: Metric.window))) {
                    model.closeLightbox()
                    model.clearSearch()
                    await model.refreshTimeline()
                    model.voiceNotesEnabled = true
                },
                Snapshot.RenderCase(name: "18-quicknote-image-1080x720-light", scheme: .light, expectedSize: Metric.window, view: AnyView(WindowWithQuickNoteStandIn(size: Metric.window))) {
                    model.closeLightbox()
                    model.clearSearch()
                    await model.refreshTimeline()
                    model.voiceNotesEnabled = true
                },
            ]
            + both("19-reading-collapsed-raw-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.closeLightbox()
                model.clearSearch()
                model.voiceNotesEnabled = false
                let now = SyntheticFatfishData.now
                let rawDump = """
                    Search index rebuild · 14,820 items indexed in 182 ms
                    ## Visible screen text
                    Sidebar · Timeline · Reading Column · Search
                    Filter: All · Windows · Notes · Code · Pictures
                    src/journal/read.rs:418 — hybrid RRF fusion (BM25 + dense vectors)
                    src/engine/lens.rs:142 — app bundle lookup for Ghostty, Zed, Cursor, Linear
                    tests/search_eval.rs — recall@10 = 0.94, MRR = 0.89, 0 regressions
                    Status: local journal encrypted · zero network · capture live
                    """
                let longDiff = """
                    src/appshot/ocr.rs      | 84 ++++++++++++++++++++++-----
                    src/journal/read.rs     | 42 +++++++++++---
                    src/engine/lens.rs      | 19 ++++++
                    native/AppGlyph.swift   | 210 ++++++++++++++++++++++++++++++++++++
                    native/Controls.swift   | 31 +++++++---
                    5 files changed, 355 insertions(+), 31 deletions(-)
                    """
                let showcase = [
                    Moment(
                        id: "qa-raw-1",
                        title: "App icons & semi-visible raw text",
                        items: [
                            MomentItem(
                                id: "qa-raw-claude",
                                kind: .code,
                                app: AppIdentity(name: "Claude Code"),
                                place: "fatfish",
                                title: "Add first-class icons for supported apps and collapse long raw captures",
                                body: "Keep short notes expanded inline and fold long dumps behind a subtle fade.",
                                capturedAt: now,
                                feeder: .transcript
                            ),
                            MomentItem(
                                id: "qa-raw-ghostty",
                                kind: .appshot,
                                app: AppIdentity(name: "Ghostty"),
                                title: "cargo test --workspace — Ghostty",
                                body: rawDump,
                                capturedAt: now.addingTimeInterval(-90)
                            ),
                            MomentItem(
                                id: "qa-raw-git",
                                kind: .code,
                                app: AppIdentity(name: "Git"),
                                place: "fatfish",
                                title: "feat(app): first-class icons and collapsible raw text",
                                body: longDiff,
                                capturedAt: now.addingTimeInterval(-180),
                                feeder: .git
                            ),
                        ],
                        startedAt: now.addingTimeInterval(-180)
                    )!,
                    Moment(
                        id: "qa-raw-2",
                        title: "Linear · Codex · Cursor triage",
                        items: [
                            MomentItem(
                                id: "qa-raw-linear",
                                kind: .appshot,
                                app: AppIdentity(name: "Linear"),
                                title: "Search quality & Liquid Glass menus",
                                body: "Triage open polish items before release.",
                                capturedAt: now.addingTimeInterval(-3600)
                            ),
                            MomentItem(
                                id: "qa-raw-codex",
                                kind: .code,
                                app: AppIdentity(name: "Codex"),
                                place: "fatfish",
                                title: "Audit bundle ID resolution for macOS apps",
                                capturedAt: now.addingTimeInterval(-3660),
                                feeder: .codex
                            ),
                            MomentItem(
                                id: "qa-raw-cursor",
                                kind: .code,
                                app: AppIdentity(name: "Cursor"),
                                place: "fatfish",
                                title: "Verify WCAG AA contrast on dark graphite",
                                capturedAt: now.addingTimeInterval(-3720),
                                feeder: .cursor
                            ),
                        ],
                        startedAt: now.addingTimeInterval(-3720)
                    )!,
                    Moment(
                        id: "qa-raw-3",
                        title: "Chrome · Figma · Slack · VS Code",
                        items: [
                            MomentItem(
                                id: "qa-raw-chrome",
                                kind: .appshot,
                                app: AppIdentity(name: "Google Chrome"),
                                title: "RFC 0042 — Google Chrome",
                                capturedAt: now.addingTimeInterval(-7200)
                            ),
                            MomentItem(
                                id: "qa-raw-figma",
                                kind: .appshot,
                                app: AppIdentity(name: "Figma"),
                                title: "Menu icons & Liquid Glass tokens",
                                capturedAt: now.addingTimeInterval(-7240)
                            ),
                            MomentItem(
                                id: "qa-raw-slack",
                                kind: .appshot,
                                app: AppIdentity(name: "Slack"),
                                title: "#design-review — Slack",
                                capturedAt: now.addingTimeInterval(-7280)
                            ),
                        ],
                        startedAt: now.addingTimeInterval(-7280)
                    )!,
                    Moment(
                        id: "qa-raw-4",
                        title: "VS Code · Obsidian · Zed",
                        items: [
                            MomentItem(
                                id: "qa-raw-vscode",
                                kind: .appshot,
                                app: AppIdentity(name: "Visual Studio Code"),
                                title: "ReadingColumnView.swift",
                                capturedAt: now.addingTimeInterval(-10800)
                            ),
                            MomentItem(
                                id: "qa-raw-obsidian",
                                kind: .appshot,
                                app: AppIdentity(name: "Obsidian"),
                                title: "Release checklist",
                                capturedAt: now.addingTimeInterval(-10840)
                            ),
                            MomentItem(
                                id: "qa-raw-zed",
                                kind: .appshot,
                                app: AppIdentity(name: "Zed"),
                                title: "lens.rs — Zed",
                                capturedAt: now.addingTimeInterval(-10880)
                            ),
                        ],
                        startedAt: now.addingTimeInterval(-10880)
                    )!,
                ]
                model.setSyntheticMoments(showcase)
            }

        let status = await Snapshot.render(cases: cases, model: model, to: directory, okPrefix: "QA OK ", failPrefix: "QA FAIL: ")
        model.voiceNotesEnabled = false
        if status == 0 {
            print("QA PASS: all \(cases.count) layout checks and assertions succeeded")
        }
        return status
    }

    private static func scrollViews(in view: NSView) -> [NSScrollView] {
        var found: [NSScrollView] = []
        if let scroll = view as? NSScrollView {
            found.append(scroll)
        }
        for subview in view.subviews {
            found.append(contentsOf: scrollViews(in: subview))
        }
        return found
    }
}

/// Renders the exact Settings sheet centered inside the real window dimensions with backdrop scrim,
/// proving visually and mathematically that the sheet fits inside both default and minimum windows.
private struct WindowWithSheetStandIn: View {
    @Environment(\.colorScheme) private var scheme
    let size: CGSize

    var body: some View {
        let palette = AppPalette.of(scheme)
        let card = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        ZStack(alignment: .top) {
            WindowStandIn(size: size)
            Color.black.opacity(scheme == .dark ? 0.35 : 0.08)
            SettingsSheetView()
                .clipShape(card)
                .overlay { card.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
                .compositingGroup()
                .shadow(color: .black.opacity(scheme == .dark ? 0.42 : 0.14), radius: 22, y: 10)
                .padding(.top, Metric.toolbarHeight + 8)
        }
        .frame(width: size.width, height: size.height)
    }
}

/// Renders the Quick Note sheet with an attached synthetic picture centered inside the real window.
private struct WindowWithQuickNoteStandIn: View {
    @Environment(\.colorScheme) private var scheme
    let size: CGSize

    var body: some View {
        let palette = AppPalette.of(scheme)
        let card = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        ZStack(alignment: .top) {
            WindowStandIn(size: size)
            Color.black.opacity(scheme == .dark ? 0.35 : 0.08)
            QuickNoteView(
                initialText: "Checkout confirmation banner after switching to Apple Pay.",
                initialAttachment: Snapshot.syntheticQuickNoteAttachment(scheme: scheme)
            )
            .clipShape(card)
            .overlay { card.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
            .compositingGroup()
            .shadow(color: .black.opacity(scheme == .dark ? 0.42 : 0.14), radius: 22, y: 10)
            .padding(.top, Metric.toolbarHeight + 36)
        }
        .frame(width: size.width, height: size.height)
    }
}
