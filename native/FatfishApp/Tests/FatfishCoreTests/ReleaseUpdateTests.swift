import FatfishCore
import Foundation
import Testing

@Suite struct ReleaseUpdateTests {
    @Test func installedAlphaCanUpdateToStableWithoutOfferingAlphasToStableUsers() throws {
        let old = try #require(AppVersion(parsing: "0.3.5"))
        let alpha = try #require(AppVersion(parsing: "0.4.0", prerelease: "alpha.1"))
        let later = try #require(AppVersion(parsing: "0.4.0", prerelease: "alpha.10"))
        let stable = try #require(AppVersion(parsing: "0.4.0"))
        #expect(alpha.description == "0.4.0-alpha.1")
        #expect(alpha.tag == "v0.4.0-alpha.1")
        #expect([stable, later, old, alpha].sorted() == [old, alpha, later, stable])
        #expect(ReleaseUpdate.available(latest: old, current: alpha) == nil)
        #expect(ReleaseUpdate.available(latest: alpha, current: old) == nil)
        #expect(ReleaseUpdate.available(latest: later, current: alpha) == nil)
        #expect(ReleaseUpdate.available(latest: stable, current: alpha)?.tag == "v0.4.0")
        #expect(ReleaseUpdate.parseVersion(fromRedirectLocation: "/kristianernst/fatfish/releases/tag/\(alpha.tag)") == nil)
        for invalid in ["alpha", "alpha.0", "alpha.01", "alpha.+1", "alpha.-1", "alpha.1/other", "beta.1"] {
            #expect(AppVersion(parsing: "0.4.0", prerelease: invalid) == nil)
        }
    }

    @Test func appVersionParsesStrictStableSemver() {
        #expect(AppVersion(parsing: "0.2.0") == AppVersion(major: 0, minor: 2, patch: 0))
        #expect(AppVersion(parsing: "v0.2.1") == AppVersion(major: 0, minor: 2, patch: 1))
        #expect(AppVersion(parsing: " V10.20.30 \n") == AppVersion(major: 10, minor: 20, patch: 30))
        #expect(AppVersion(parsing: "0.2.1")?.tag == "v0.2.1")
        #expect(AppVersion(parsing: "v0.2.1")?.description == "0.2.1")

        #expect(AppVersion(parsing: "") == nil)
        #expect(AppVersion(parsing: "0.2") == nil)
        #expect(AppVersion(parsing: "0.2.0.1") == nil)
        #expect(AppVersion(parsing: "v0.2.0-rc1") == nil)
        #expect(AppVersion(parsing: "v0.2.0+build") == nil)
        #expect(AppVersion(parsing: "../v0.2.0") == nil)
        #expect(AppVersion(parsing: "v0.-1.0") == nil)
    }

    @Test func appVersionComparesNumericallyNotLexicographically() throws {
        let v020 = try #require(AppVersion(parsing: "0.2.0"))
        let v021 = try #require(AppVersion(parsing: "0.2.1"))
        let v0100 = try #require(AppVersion(parsing: "0.10.0"))
        let v100 = try #require(AppVersion(parsing: "1.0.0"))

        #expect(v020 < v021)
        #expect(v021 < v0100)
        #expect(v0100 < v100)
        #expect(ReleaseUpdate.available(latest: v021, current: v020)?.version == v021)
        #expect(ReleaseUpdate.available(latest: v020, current: v020) == nil)
        #expect(ReleaseUpdate.available(latest: v020, current: v021) == nil)
    }

    @Test func parseVersionFromRedirectLocationPinsHostAndRepo() {
        #expect(
            ReleaseUpdate.parseVersion(fromRedirectLocation: "https://github.com/kristianernst/fatfish/releases/tag/v0.2.1")
                == AppVersion(major: 0, minor: 2, patch: 1))
        #expect(
            ReleaseUpdate.parseVersion(fromRedirectLocation: "/kristianernst/fatfish/releases/tag/v0.3.0")
                == AppVersion(major: 0, minor: 3, patch: 0))

        // Reject plain HTTP, foreign hosts, wrong repo, traversal, or pre-release tags.
        #expect(ReleaseUpdate.parseVersion(fromRedirectLocation: "http://github.com/kristianernst/fatfish/releases/tag/v0.2.1") == nil)
        #expect(ReleaseUpdate.parseVersion(fromRedirectLocation: "https://evil.example/kristianernst/fatfish/releases/tag/v0.2.1") == nil)
        #expect(ReleaseUpdate.parseVersion(fromRedirectLocation: "https://github.com.evil.example/kristianernst/fatfish/releases/tag/v0.2.1") == nil)
        #expect(ReleaseUpdate.parseVersion(fromRedirectLocation: "https://github.com/other/fatfish/releases/tag/v0.2.1") == nil)
        #expect(ReleaseUpdate.parseVersion(fromRedirectLocation: "https://github.com/kristianernst/fatfish/releases/tag/v0.2.1/extra") == nil)
        #expect(ReleaseUpdate.parseVersion(fromRedirectLocation: "https://github.com/kristianernst/fatfish/releases/tag/v0.2.1-beta.1") == nil)
        #expect(ReleaseUpdate.parseVersion(fromRedirectLocation: "https://github.com/kristianernst/fatfish/releases") == nil)
    }

    @Test func parseSHA256ValidatesDigestAndExpectedFilename() {
        let digest = String(repeating: "a1b2c3d4", count: 8)
        let upper = digest.uppercased()
        #expect(ReleaseUpdate.parseSHA256(fromChecksumText: "\(digest)  fatfish-macos-arm64.tar.gz\n") == digest)
        #expect(ReleaseUpdate.parseSHA256(fromChecksumText: "\(upper) *fatfish-macos-arm64.tar.gz\n") == digest)
        #expect(ReleaseUpdate.parseSHA256(fromChecksumText: "\(digest)  ./fatfish-macos-arm64.tar.gz\n") == digest)

        #expect(ReleaseUpdate.parseSHA256(fromChecksumText: "\(digest)  fatfish-linux-x86_64.tar.gz\n") == nil)
        #expect(ReleaseUpdate.parseSHA256(fromChecksumText: "deadbeef  fatfish-macos-arm64.tar.gz\n") == nil)
        #expect(ReleaseUpdate.parseSHA256(fromChecksumText: "\(String(repeating: "z", count: 64))  fatfish-macos-arm64.tar.gz\n") == nil)
        #expect(ReleaseUpdate.parseSHA256(fromChecksumText: "") == nil)
    }

    @Test func updatePreferencesDefaultOffAndRespectPollInterval() throws {
        let suite = "fatfish.test.updates.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        #expect(!UpdatePreferencesStore.isAutomaticCheckEnabled(in: defaults))
        #expect(UpdatePreferencesStore.lastCheckedAt(in: defaults) == nil)

        let t0 = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(!UpdatePreferencesStore.shouldRunAutomaticCheck(automaticEnabled: false, lastCheckedAt: nil, now: t0))
        #expect(UpdatePreferencesStore.shouldRunAutomaticCheck(automaticEnabled: true, lastCheckedAt: nil, now: t0))

        UpdatePreferencesStore.setAutomaticCheckEnabled(true, in: defaults)
        #expect(UpdatePreferencesStore.isAutomaticCheckEnabled(in: defaults))
        UpdatePreferencesStore.setLastCheckedAt(t0, in: defaults)
        #expect(UpdatePreferencesStore.lastCheckedAt(in: defaults) == t0)

        let twelveHoursLater = t0.addingTimeInterval(12 * 3600)
        let oneDayLater = t0.addingTimeInterval(24 * 3600)
        #expect(!UpdatePreferencesStore.shouldRunAutomaticCheck(automaticEnabled: true, lastCheckedAt: t0, now: twelveHoursLater))
        #expect(UpdatePreferencesStore.shouldRunAutomaticCheck(automaticEnabled: true, lastCheckedAt: t0, now: oneDayLater))
        #expect(UpdatePreferencesStore.secondsUntilNextPoll(lastCheckedAt: t0, now: twelveHoursLater) == 12 * 3600)
        #expect(UpdatePreferencesStore.secondsUntilNextPoll(lastCheckedAt: t0, now: oneDayLater) == 0)
    }

    @Test func failedUpdateStateRetainsAvailableUpdateWhenProvided() throws {
        let update = ReleaseUpdate(version: try #require(AppVersion(parsing: "0.2.3")))
        #expect(UpdateCheckState.failed("Network error").availableUpdate == nil)
        #expect(UpdateCheckState.failed("Install failed", available: update).availableUpdate == update)
        #expect(!UpdateCheckState.failed("Install failed", available: update).isBusy)
    }
}
