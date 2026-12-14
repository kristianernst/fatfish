import AppKit
import Testing

@testable import FatfishOnboard

@MainActor
@Suite struct OnboardDesktopSessionTests {
    @MainActor private final class Desktop {
        var available = true
        var interruptions = 0
    }

    nonisolated static let lock = Notification.Name("com.apple.screenIsLocked")

    @Test(arguments: [
        NSWorkspace.willSleepNotification, NSWorkspace.screensDidSleepNotification,
        NSWorkspace.sessionDidResignActiveNotification, lock,
    ])
    func interruptionsRequireAnExplicitResume(_ name: Notification.Name) {
        let workspace = NotificationCenter()
        let distributed = NotificationCenter()
        let desktop = Desktop()
        let session = OnboardDesktopSession(
            workspace: workspace, distributed: distributed,
            available: { desktop.available }, onInterrupt: { desktop.interruptions += 1 })
        #expect(session.check())
        let center = name == Self.lock ? distributed : workspace
        center.post(name: name, object: nil)
        #expect(session.interrupted && desktop.interruptions == 1)
        desktop.available = false
        workspace.post(name: NSWorkspace.screensDidSleepNotification, object: nil)
        #expect(!session.resume())
        #expect(!session.check() && desktop.interruptions == 1)
        desktop.available = true
        workspace.post(name: NSWorkspace.didWakeNotification, object: nil)
        workspace.post(name: NSWorkspace.sessionDidBecomeActiveNotification, object: nil)
        distributed.post(name: Notification.Name("com.apple.screenIsUnlocked"), object: nil)
        #expect(!session.check())
        #expect(session.resume())
        #expect(session.check() && !session.interrupted)
        center.post(name: name, object: nil)
        #expect(desktop.interruptions == 2)
    }

    @Test func aLockedStartAndAnInterruptionDuringSetupBothFailClosed() {
        let center = NotificationCenter()
        let desktop = Desktop()
        desktop.available = false
        let session = OnboardDesktopSession(
            workspace: center, distributed: center,
            available: { desktop.available }, onInterrupt: { desktop.interruptions += 1 })
        #expect(!session.check())
        desktop.available = true
        #expect(!session.check())
        #expect(session.resume())
        #expect(session.check())
        desktop.available = false
        #expect(!session.check())
        #expect(session.interrupted && desktop.interruptions == 2)
    }

    @Test func backgroundNotificationDoesNotWaitForTheMainActor() async {
        let center = NotificationCenter()
        let desktop = Desktop()
        let session = OnboardDesktopSession(
            workspace: center, distributed: center,
            available: { true }, onInterrupt: { desktop.interruptions += 1 })

        // Simulate the main actor waiting for a worker which posts the
        // notification before returning. Bound the wait even on regression.
        let returned = Self.postWhileMainActorIsBusy(center)
        #expect(returned)
        #expect(session.interrupted && !session.check())
        #expect(!session.resume())
        await withCheckedContinuation { done in
            DispatchQueue.main.async { done.resume() }
        }
        #expect(session.interrupted && desktop.interruptions == 1)
        #expect(session.resume() && session.check())
    }

    private static func postWhileMainActorIsBusy(_ center: NotificationCenter) -> Bool {
        let returned = DispatchSemaphore(value: 0)
        DispatchQueue.global(qos: .userInitiated).async {
            center.post(name: Self.lock, object: nil)
            returned.signal()
        }
        return returned.wait(timeout: .now() + 1) == .success
    }

    @Test func aQueuedLockCannotPauseAgainAfterAnOverlappingSleepAndResume() async {
        let center = NotificationCenter()
        let desktop = Desktop()
        let session = OnboardDesktopSession(
            workspace: center, distributed: center,
            available: { true }, onInterrupt: { desktop.interruptions += 1 })
        let returned = Self.postWhileMainActorIsBusy(center)
        #expect(returned)
        center.post(name: NSWorkspace.willSleepNotification, object: nil)
        #expect(session.interrupted && desktop.interruptions == 1)
        #expect(session.resume())
        await withCheckedContinuation { done in
            DispatchQueue.main.async { done.resume() }
        }
        #expect(session.check() && desktop.interruptions == 1)
    }

    @Test func closingTheWalkthroughReleasesBothObservers() {
        let center = NotificationCenter()
        let desktop = Desktop()
        weak var released: OnboardDesktopSession?
        do {
            let session = OnboardDesktopSession(
                workspace: center, distributed: center,
                available: { true }, onInterrupt: { desktop.interruptions += 1 })
            released = session
            #expect(session.check())
        }
        #expect(released == nil)
        center.post(name: Self.lock, object: nil)
        center.post(name: NSWorkspace.willSleepNotification, object: nil)
        #expect(desktop.interruptions == 0)
    }
}
