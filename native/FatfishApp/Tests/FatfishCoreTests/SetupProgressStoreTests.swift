import FatfishCore
import Foundation
import Testing

@Suite struct SetupProgressStoreTests {
    @Test func persistsPermissionsAndSourcesAcrossRestartAndClearsOnCompletion() {
        let suite = "org.fatfish.tests.setup-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }

        #expect(SetupProgressStore.load(from: defaults) == nil)

        // Journal step is derived from `fatfish status` and never persisted.
        SetupProgressStore.save(.journal, to: defaults)
        #expect(SetupProgressStore.load(from: defaults) == nil)

        // Permissions survives macOS Quit & Reopen after Screen Recording is granted.
        SetupProgressStore.save(.permissions, to: defaults)
        #expect(SetupProgressStore.load(from: defaults) == .permissions)

        SetupProgressStore.save(.sources, to: defaults)
        #expect(SetupProgressStore.load(from: defaults) == .sources)

        // Completing setup clears the persisted marker.
        SetupProgressStore.save(nil, to: defaults)
        #expect(SetupProgressStore.load(from: defaults) == nil)

        // Corrupt or unknown values are ignored safely.
        defaults.set("unknown-step", forKey: SetupProgressStore.key)
        #expect(SetupProgressStore.load(from: defaults) == nil)
    }
}
