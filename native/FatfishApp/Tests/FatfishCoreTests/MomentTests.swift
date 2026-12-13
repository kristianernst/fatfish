import Foundation
import Testing

@testable import FatfishCore

private let at = SyntheticFatfishData.at

private func item(_ id: String, _ time: String, _ kind: ItemKind = .appshot, _ app: String = "Editor", day: Int = 7) -> MomentItem {
    MomentItem(id: id, kind: kind, app: AppIdentity(name: app), title: "\(app) \(id)", capturedAt: at(day, time))
}

@Suite struct MomentGroupingTests {
    @Test func aMomentIsASessionNotAClockBucket() {
        // 14:14 and 14:16 sit either side of a quarter hour, and belong together.
        let moments = Moment.grouped([item("a", "14:14"), item("b", "14:16")])
        #expect(moments.count == 1)
        #expect(moments[0].startedAt == at(7, "14:14"))
    }

    @Test func steadyWorkAcrossAnHourIsOneMoment() {
        let items = ["14:02", "14:12", "14:22", "14:32", "14:42", "14:52", "15:02"].enumerated().map { item("i\($0)", $1) }
        let moments = Moment.grouped(items)
        #expect(moments.count == 1)
        #expect(moments[0].items.count == 7)
        #expect(moments[0].startedAt == at(7, "14:02"))
    }

    @Test func quietStartsANewMoment() {
        let moments = Moment.grouped([item("a", "09:00"), item("b", "09:20"), item("c", "09:41"), item("d", "13:07")])
        #expect(moments.map { $0.items.map(\.id) } == [["d"], ["c"], ["b", "a"]])
        // Each time is a real capture time: never rounded, never a range.
        #expect(moments.map(\.startedAt) == [at(7, "13:07"), at(7, "09:41"), at(7, "09:00")])
    }

    @Test func orderInDoesNotMatter() {
        let items = [item("a", "09:00"), item("b", "09:05"), item("c", "11:00"), item("d", "11:01")]
        #expect(Moment.grouped(items) == Moment.grouped(items.reversed()))
        #expect(Moment.grouped([]).isEmpty)
    }

    @Test func aMomentKeepsItsIdentityWhileItGrows() {
        let before = Moment.grouped([item("a", "09:00"), item("b", "09:05")])
        let after = Moment.grouped([item("a", "09:00"), item("b", "09:05"), item("c", "09:10")])
        #expect(before[0].id == "a")
        #expect(after[0].id == before[0].id)
    }
}

@Suite struct MomentTests {
    @Test func noItemsNoMoment() {
        #expect(Moment(items: []) == nil)
    }

    @Test func theNewestWindowNamesIt() throws {
        let moment = try #require(Moment(items: [item("a", "09:00"), item("b", "09:05", .appshot, "Browser"), item("c", "09:10", .note, "Notes")]))
        #expect(moment.title == "Browser b")
        #expect(moment.items.map(\.id) == ["c", "b", "a"])
        #expect(moment.startedAt == at(7, "09:00"))
    }

    @Test func withNoWindowTheNewestItemNamesIt() throws {
        let moment = try #require(Moment(items: [item("a", "09:00", .code, "Git"), item("b", "09:05", .note, "Notes")]))
        #expect(moment.title == "Notes b")
    }

    @Test func aRowStacksThreeAppsAtMostWindowsFirst() throws {
        let moment = try #require(Moment(items: [
            item("a", "09:09", .code, "Git"), item("b", "09:08", .note, "Notes"), item("c", "09:07", .appshot, "Design"),
            item("d", "09:06", .appshot, "Browser"), item("e", "09:05", .appshot, "Editor"), item("f", "09:04", .appshot, "Terminal"),
            item("g", "09:03", .appshot, "Design"),
        ]))
        #expect(moment.leadItems.map(\.app.name) == ["Design", "Browser", "Editor"])
        #expect(moment.leadItems.count <= Moment.maxStackedApps)
    }

    @Test func eachSourceIsStackedOnce() throws {
        let moment = try #require(Moment(items: [item("a", "09:00"), item("b", "09:01"), item("c", "09:02", .note, "Notes")]))
        #expect(moment.leadItems.map(\.id) == ["b", "c"])
        // An app called Notes and a note are not the same source.
        let both = try #require(Moment(items: [item("a", "09:00", .appshot, "Notes"), item("b", "09:01", .note, "Notes")]))
        #expect(both.leadItems.count == 2)
        // Two commits from Git share one glyph; distinct sources (Git + Claude Code) stack separately.
        let sameCode = try #require(Moment(items: [
            item("a", "09:00", .code, "Git"),
            item("b", "09:01", .code, "Git"),
        ]))
        #expect(sameCode.leadItems.map(\.id) == ["b"])
        let distinctCode = try #require(Moment(items: [
            MomentItem(id: "a", kind: .code, app: AppIdentity(name: "Git"), title: "Git a", capturedAt: at(7, "09:00"), feeder: .git),
            MomentItem(id: "b", kind: .code, app: AppIdentity(name: "Claude Code"), title: "Claude b", capturedAt: at(7, "09:01"), feeder: .transcript),
            MomentItem(id: "c", kind: .code, app: AppIdentity(name: "Codex"), title: "Codex c", capturedAt: at(7, "09:02"), feeder: .codex),
            MomentItem(id: "d", kind: .code, app: AppIdentity(name: "Cursor"), title: "Cursor d", capturedAt: at(7, "09:03"), feeder: .cursor),
        ]))
        #expect(distinctCode.leadItems.map(\.id) == ["d", "c", "b"])
    }

    @Test(arguments: SyntheticFatfishData.moments)
    func noSyntheticRowStacksMoreThanThree(moment: Moment) {
        #expect((1...Moment.maxStackedApps).contains(moment.leadItems.count))
    }

    @Test func nearDuplicateOfDefaultsToNilAndPreservesExplicitID() {
        let plain = item("a", "09:00")
        #expect(plain.nearDuplicateOf == nil)
        let dup = MomentItem(
            id: "b", kind: .appshot, app: AppIdentity(name: "Design"),
            title: "Design b", capturedAt: at(7, "09:01"), hasImage: true, nearDuplicateOf: "a")
        #expect(dup.nearDuplicateOf == "a")
    }
}

@Suite struct DaySectionTests {
    let calendar = SyntheticFatfishData.calendar

    @Test func sectionsAreTodayYesterdayThenTheDate() {
        let sections = MomentDaySection.sections(of: SyntheticFatfishData.moments, calendar: calendar)
        #expect(sections.map { $0.title(now: SyntheticFatfishData.now, calendar: calendar) } == ["Today", "Yesterday", "Dec 5"])
        #expect(sections.map(\.moments.count) == [4, 2, 1])
        #expect(sections[0].day == at(7, "00:00"))
    }

    @Test func momentsInADayAreNewestFirst() {
        for section in MomentDaySection.sections(of: SyntheticFatfishData.moments.shuffled(), calendar: calendar) {
            #expect(section.moments.map(\.startedAt) == section.moments.map(\.startedAt).sorted(by: >))
        }
    }

    @Test func aMomentBelongsToTheDayItStarted() throws {
        let late = try #require(Moment(items: [item("a", "23:55", day: 6), item("b", "00:05")]))
        let sections = MomentDaySection.sections(of: [late], calendar: calendar)
        #expect(sections.map { $0.title(now: SyntheticFatfishData.now, calendar: calendar) } == ["Yesterday"])
    }

    @Test func nothingCapturedNoSections() {
        #expect(MomentDaySection.sections(of: [], calendar: calendar).isEmpty)
    }
}

@Suite struct SearchScopeTests {
    @Test func scopesReadAsTheUISaysThem() {
        #expect(SearchScope.allCases.map(\.label) == ["All", "Windows", "Notes", "Code", "Pictures"])
    }

    @Test func everyFeederIsInExactlyOneNarrowScope() {
        for feeder in Feeder.allCases {
            #expect(SearchScope.allCases.filter { $0 != .all && $0 != .pictures && $0.contains(feeder.kind) }.count == 1)
            #expect(SearchScope.all.contains(feeder.kind))
            #expect(SearchScope.pictures.contains(feeder.kind))
        }
    }

    @Test func aScopeAsksFatfishForItsFeedersOnly() {
        #expect(SearchScope.all.feeders.isEmpty)
        #expect(SearchScope.pictures.feeders.isEmpty)
        #expect(SearchScope.appshots.feeders == [.window])
        #expect(SearchScope.notes.feeders == [.note])
        #expect(SearchScope.code.feeders == [.git, .shell, .transcript, .codex, .cursor])
    }

    @Test func picturesScopeSetsHasImageAndMatchesPicturedItemsAcrossKinds() {
        #expect(SearchScope.pictures.hasImage)
        for scope in SearchScope.allCases where scope != .pictures {
            #expect(!scope.hasImage)
        }
        let picturedWindow = MomentItem(id: "w1", kind: .appshot, app: AppIdentity(name: "Design"), title: "W", capturedAt: at(7, "10:00"), hasImage: true)
        let plainWindow = MomentItem(id: "w2", kind: .appshot, app: AppIdentity(name: "Design"), title: "W", capturedAt: at(7, "10:01"), hasImage: false)
        let picturedNote = MomentItem(id: "n1", kind: .note, app: AppIdentity(name: "Notes"), title: "N", capturedAt: at(7, "10:02"), hasImage: true)
        let plainNote = MomentItem(id: "n2", kind: .note, app: AppIdentity(name: "Notes"), title: "N", capturedAt: at(7, "10:03"), hasImage: false)
        let codeItem = MomentItem(id: "c1", kind: .code, app: AppIdentity(name: "Git"), title: "C", capturedAt: at(7, "10:04"), hasImage: false)

        #expect(SearchScope.pictures.matches(picturedWindow))
        #expect(!SearchScope.pictures.matches(plainWindow))
        #expect(SearchScope.pictures.matches(picturedNote))
        #expect(!SearchScope.pictures.matches(plainNote))
        #expect(!SearchScope.pictures.matches(codeItem))

        #expect(SearchScope.appshots.matches(plainWindow))
        #expect(!SearchScope.appshots.matches(picturedNote))
        #expect(SearchScope.notes.matches(picturedNote))
        #expect(SearchScope.notes.matches(plainNote))
        #expect(SearchScope.code.matches(codeItem))
        #expect(SearchScope.all.matches(plainWindow))
        #expect(SearchScope.all.matches(picturedNote))
    }

    @Test func sourcesAreNamedForAPersonAndForTheCLI() {
        #expect(Feeder.note.cliName == "notes")
        #expect(Feeder.transcript.cliName == "transcripts")
        #expect(Feeder.window.cliName == "window")
        for feeder in Feeder.allCases {
            #expect(feeder.label.first?.isUppercase == true)
            #expect(!feeder.summary.isEmpty)
        }
    }
}

@Suite struct FishStateTests {
    let granted = PermissionStatus(accessibility: true, screenRecording: true)
    let nothing = PermissionStatus(accessibility: false, screenRecording: false)

    func status(_ sources: [SourceStatus], _ continuity: JournalStatus.Continuity = .healthy) -> Result<JournalStatus, FatfishError> {
        .success(JournalStatus(captureEnabled: sources.contains(where: \.isOn), continuity: continuity, sources: sources))
    }

    @Test func offUntilThePersonSaysGo() {
        #expect(FishState(status: nil, permissions: nothing) == .idle)
        #expect(FishState(status: status([], .firstRun), permissions: nothing) == .idle)
        #expect(FishState(status: status([SourceStatus(feeder: .git, state: .off)]), permissions: granted) == .idle)
        #expect(FishState(status: status([SourceStatus(feeder: .git, state: .paused)]), permissions: granted) == .idle)
    }

    @Test(arguments: [SourceStatus.State.live, .idle, .enabled])
    func liveWhileASourceIsOn(state: SourceStatus.State) {
        let fish = FishState(status: status([SourceStatus(feeder: .git, state: state), SourceStatus(feeder: .note, state: .off)]), permissions: nothing)
        #expect(fish == .live)
    }

    @Test func aGapNeedsThePerson() {
        let git = [SourceStatus(feeder: .git, state: .live)]
        #expect(FishState(status: status(git, .gap(since: nil, feeder: .git)), permissions: granted) == .attention("Git stopped"))
        #expect(FishState(status: status(git, .gap(since: nil, feeder: nil)), permissions: granted) == .attention("Some capture may be missing"))
        #expect(FishState(status: status([SourceStatus(feeder: .shell, state: .failed)]), permissions: granted) == .attention("Shell stopped"))
    }

    @Test func windowsNeedAccessibilityAndPicturesNeedScreenRecording() {
        let text = [SourceStatus(feeder: .window, state: .enabled)]
        let pictures = [SourceStatus(feeder: .window, state: .enabled, imagesEnabled: true)]
        let textOnly = PermissionStatus(accessibility: true, screenRecording: false)
        #expect(FishState(status: status(text), permissions: nothing) == .attention("Allow Accessibility to capture windows"))
        #expect(FishState(status: status(text), permissions: textOnly) == .live)
        #expect(FishState(status: status(pictures), permissions: textOnly) == .attention("Allow Screen Recording for window pictures"))
        #expect(FishState(status: status(pictures), permissions: granted) == .live)
        // Paused or off, a missing permission is nobody's problem yet.
        #expect(FishState(status: status([SourceStatus(feeder: .window, state: .paused)]), permissions: nothing) == .idle)
    }

    @Test func permissionPromptsStaySeparateFromPersistentSourceWarnings() {
        let window = SourceStatus(feeder: .window, state: .enabled, imagesEnabled: true)
        let missing = PermissionStatus(accessibility: false, screenRecording: false)
        #expect(FishState.sourceMessage(status([window])) == nil)
        #expect(FishState.permissionMessage(window: window, permissions: missing) == CaptureOutcome.permissionNeeded.sentence)
        #expect(FishState.permissionMessage(window: window, permissions: granted) == nil)
        let gap = status([window], .gap(since: nil, feeder: .git))
        #expect(FishState.sourceMessage(gap) == "Git stopped")
        #expect(FishState(status: gap, permissions: missing) == .attention("Git stopped"))
    }

    @Test func aBrokenSetupIsSaidInWordsAndABusyJournalPasses() {
        #expect(FishState(status: .failure(.notInstalled), permissions: granted) == .attention("fatfish isn't installed yet"))
        #expect(FishState(status: .failure(.notInitialized), permissions: granted) == .attention("fatfish isn't set up on this Mac yet"))
        #expect(FishState(status: .failure(.journalUnavailable), permissions: granted) == .attention("fatfish couldn't open the journal"))
        #expect(FishState(status: .failure(.busy), permissions: granted) == .idle)
    }

    @Test func theSyntheticJournalIsLive() {
        #expect(FishState(status: .success(SyntheticFatfishData.status), permissions: SyntheticFatfishData.permissions) == .live)
    }
}
