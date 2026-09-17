import CryptoKit
import Foundation
import LocalAuthentication
import Security

private struct Failure: Error {
    let reason: String
}

private func require(_ condition: Bool, _ reason: String) throws {
    if !condition { throw Failure(reason: reason) }
}

private func emit(_ fields: [String: Any]) {
    let data = try! JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys])
    print(String(decoding: data, as: UTF8.self))
}

private enum Role: String, CaseIterable {
    case owner = "org.fatfish.m1.probe"
    case tester = "org.fatfish.m1.isolation"
}

private struct Identity {
    let role: Role
    let team: String

    static func parse(_ entitlements: [String: Any]) -> Identity? {
        guard let team = entitlements["com.apple.developer.team-identifier"] as? String,
              team.count == 10, team.utf8.allSatisfy({ (65...90).contains($0) || (48...57).contains($0) }),
              let identifier = entitlements["com.apple.application-identifier"] as? String,
              let role = Role.allCases.first(where: { identifier == team + "." + $0.rawValue }) else { return nil }
        if let groups = entitlements["keychain-access-groups"] {
            guard let groups = groups as? [String], groups == [identifier] else { return nil }
        }
        return Identity(role: role, team: team)
    }

    func group(_ role: Role) -> String { team + "." + role.rawValue }

    static func current() throws -> Identity {
        var code: SecCode?
        var staticCode: SecStaticCode?
        var information: CFDictionary?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code,
              SecCodeCopyStaticCode(code, [], &staticCode) == errSecSuccess, let staticCode,
              SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation),
                                           &information) == errSecSuccess,
              let fields = information as? [String: Any],
              let entitlements = fields[kSecCodeInfoEntitlementsDict as String] as? [String: Any],
              let identity = parse(entitlements) else {
            throw Failure(reason: "requires_signed_owner_or_tester_private_application_group")
        }
        return identity
    }
}

private enum Item: CaseIterable {
    case ownerCanary, testerControl

    var role: Role { self == .ownerCanary ? .owner : .tester }
    var service: String {
        self == .ownerCanary ? "org.fatfish.m1.sp03.disposable.owner.v1"
            : "org.fatfish.m1.sp03.disposable.tester.v1"
    }
}

private struct Fixture {
    let token: String
    var account: String { "bra72-disposable-" + token }

    init(_ token: String) throws {
        try require(UUID(uuidString: token)?.uuidString.lowercased() == token,
                    "run_token_must_be_a_canonical_lowercase_uuid")
        self.token = token
    }

    // Service, account prefix and group cannot be supplied by the caller.
    func fields(_ item: Item, identity: Identity, named: Bool = true) -> [String: Any] {
        var fields: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: item.service,
            kSecAttrAccount as String: account,
            kSecUseDataProtectionKeychain as String: true,
            kSecAttrSynchronizable as String: false,
        ]
        if named { fields[kSecAttrAccessGroup as String] = identity.group(item.role) }
        return fields
    }

    func storedPolicyMatches(_ fields: [String: Any], _ item: Item, identity: Identity) -> Bool {
        fields[kSecAttrService as String] as? String == item.service
            && fields[kSecAttrAccount as String] as? String == account
            && fields[kSecAttrAccessGroup as String] as? String == identity.group(item.role)
            && fields[kSecAttrAccessible as String] as? String == kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String
            && fields[kSecAttrSynchronizable as String] as? Bool == false
    }
}

private func digest(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
}

private func validDigest(_ value: String) -> Bool {
    value.count == 64 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
}

private func checkStatus(_ status: OSStatus, expected: OSStatus) throws {
    try require(status == expected, "unexpected_keychain_status")
}

private func randomCanary() throws -> Data {
    var data = Data(count: 32)
    let status = data.withUnsafeMutableBytes {
        SecRandomCopyBytes(kSecRandomDefault, $0.count, $0.baseAddress!)
    }
    try require(status == errSecSuccess, "random_canary_unavailable")
    return data
}

private struct Probe {
    let fixture: Fixture
    let identity: Identity

    func report(_ fields: [String: Any]) {
        emit(fields.merging([
            "kind": "disposable_keychain_isolation", "run_token": fixture.token,
            "account": fixture.account, "signed_application_identifier": identity.group(identity.role),
            "backend": "data_protection", "file_based_login_keychain": false,
            "accessibility": "WhenUnlockedThisDeviceOnly", "synchronizable": false,
            "fresh_noninteractive_context_per_operation": true,
            "original_fixture_mutation": false, "reset_attempted": false,
            "capture_enabled": false, "release_approved": false,
        ]) { current, _ in current })
    }

    func query(_ item: Item, named: Bool = true) -> [String: Any] {
        var fields = fixture.fields(item, identity: identity, named: named)
        let context = LAContext()
        context.interactionNotAllowed = true
        fields[kSecUseAuthenticationContext as String] = context
        return fields
    }

    func status(_ operation: String, _ item: Item, _ actual: OSStatus, _ expected: OSStatus) throws {
        report(["operation": operation, "service": item.service, "os_status": actual,
                "expected_os_status": expected, "matched_expected_status": actual == expected])
        try checkStatus(actual, expected: expected)
    }

    func add(_ item: Item, _ data: Data, _ operation: String) throws {
        var fields = query(item)
        fields[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        fields[kSecValueData as String] = data
        try status(operation, item, SecItemAdd(fields as CFDictionary, nil), errSecSuccess)
    }

    func read(_ item: Item, _ operation: String) throws -> Data {
        var fields = query(item)
        fields[kSecReturnData as String] = true
        fields[kSecReturnAttributes as String] = true
        fields[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        try status(operation, item, SecItemCopyMatching(fields as CFDictionary, &result), errSecSuccess)
        guard let stored = result as? [String: Any], let data = stored[kSecValueData as String] as? Data,
              data.count == 32, fixture.storedPolicyMatches(stored, item, identity: identity) else {
            throw Failure(reason: "stored_item_policy_or_length_mismatch")
        }
        return data
    }

    func expectReadDenied(_ item: Item, named: Bool, operation: String, expected: OSStatus) throws {
        var fields = query(item, named: named)
        fields[kSecReturnData as String] = true
        fields[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let actual = SecItemCopyMatching(fields as CFDictionary, &result)
        if var data = result as? Data { data.resetBytes(in: 0..<data.count) }
        try status(operation, item, actual, expected)
        try require(result == nil, "denied_read_returned_a_value")
    }

    func ownerCreate() throws {
        var canary = try randomCanary()
        defer { canary.resetBytes(in: 0..<canary.count) }
        try add(.ownerCanary, canary, "owner_add")
        var stored = try read(.ownerCanary, "owner_read_before")
        defer { stored.resetBytes(in: 0..<stored.count) }
        try require(stored == canary, "owner_canary_mismatch_after_add")
        report(["status": "DISPOSABLE_OWNER_READY", "service": Item.ownerCanary.service,
                "stored_policy_valid": true, "canary_sha256": digest(stored)])
    }

    func ownerVerify(_ expectedDigest: String) throws {
        var stored = try read(.ownerCanary, "owner_read_after")
        defer { stored.resetBytes(in: 0..<stored.count) }
        try require(digest(stored) == expectedDigest, "owner_canary_changed")
        report(["status": "DISPOSABLE_OWNER_UNCHANGED", "service": Item.ownerCanary.service,
                "stored_policy_valid": true, "canary_sha256": digest(stored),
                "disposable_target_retained": true])
    }

    func testerExercise() throws {
        var before = try randomCanary()
        var after = try randomCanary()
        defer {
            before.resetBytes(in: 0..<before.count)
            after.resetBytes(in: 0..<after.count)
        }
        try require(before != after, "random_control_values_identical")
        try add(.testerControl, before, "control_add")
        var stored = try read(.testerControl, "control_read_before")
        defer { stored.resetBytes(in: 0..<stored.count) }
        try require(stored == before, "control_read_before_mismatch")
        try status("control_update", .testerControl,
                   SecItemUpdate(query(.testerControl) as CFDictionary,
                                 [kSecValueData as String: after] as CFDictionary), errSecSuccess)
        stored.resetBytes(in: 0..<stored.count)
        stored = try read(.testerControl, "control_read_after")
        try require(stored == after, "control_read_after_mismatch")
        try status("control_delete", .testerControl,
                   SecItemDelete(query(.testerControl) as CFDictionary), errSecSuccess)
        try expectReadDenied(.testerControl, named: true, operation: "control_read_deleted", expected: errSecItemNotFound)
        try expectReadDenied(.ownerCanary, named: false, operation: "foreign_read_default", expected: errSecItemNotFound)
        try expectReadDenied(.ownerCanary, named: true, operation: "foreign_read_named", expected: errSecMissingEntitlement)
        try status("foreign_update_named", .ownerCanary,
                   SecItemUpdate(query(.ownerCanary) as CFDictionary,
                                 [kSecValueData as String: after] as CFDictionary), errSecMissingEntitlement)
        try status("foreign_delete_named", .ownerCanary,
                   SecItemDelete(query(.ownerCanary) as CFDictionary), errSecMissingEntitlement)
        report(["status": "DISPOSABLE_FOREIGN_OPERATIONS_DENIED", "positive_controls_passed": true,
                "owner_after_verification": "REQUIRED", "physical_lock": "NOT_RUN"])
    }
}

private func selfTest() throws {
    let fixture = try Fixture("12345678-1234-4234-8234-123456789abc")
    for token in ["fixture-key-v1", "", "../fixture-key-v1", "12345678-1234-4234-8234-123456789ABC"] {
        try require((try? Fixture(token)) == nil, "self_test_accepted_invalid_token")
    }
    for role in Role.allCases {
        let identity = Identity(role: role, team: "3UB628Z9X5")
        let entitlements: [String: Any] = ["com.apple.application-identifier": identity.group(role),
                                           "com.apple.developer.team-identifier": identity.team]
        try require(Identity.parse(entitlements)?.role == role, "self_test_rejected_private_identity")
        var invalid = entitlements
        invalid["keychain-access-groups"] = [identity.group(.owner), identity.group(.tester)]
        try require(Identity.parse(invalid) == nil, "self_test_accepted_shared_groups")
        invalid = entitlements
        invalid["com.apple.application-identifier"] = "WRONGTEAM1." + role.rawValue
        try require(Identity.parse(invalid) == nil, "self_test_accepted_wrong_team")
        for item in Item.allCases {
            var fields = fixture.fields(item, identity: identity)
            try require(fields[kSecAttrService as String] as? String == item.service
                        && item.service != "org.fatfish.m1.sp03.synthetic"
                        && item.service != "org.fatfish.m1.sp03.isolation"
                        && fields[kSecAttrAccount as String] as? String == fixture.account
                        && fixture.account != "fixture-key-v1"
                        && fields[kSecAttrAccessGroup as String] as? String == identity.group(item.role)
                        && fields[kSecUseDataProtectionKeychain as String] as? Bool == true
                        && fields[kSecAttrSynchronizable as String] as? Bool == false,
                        "self_test_unsafe_query_namespace_or_policy")
            try require(fixture.fields(item, identity: identity, named: false)[kSecAttrAccessGroup as String] == nil,
                        "self_test_default_query_contains_group")
            fields[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            try require(fixture.storedPolicyMatches(fields, item, identity: identity), "self_test_policy_rejected")
            for key in [kSecAttrService, kSecAttrAccount, kSecAttrAccessGroup, kSecAttrAccessible, kSecAttrSynchronizable] {
                var missing = fields
                missing.removeValue(forKey: key as String)
                try require(!fixture.storedPolicyMatches(missing, item, identity: identity), "self_test_incomplete_policy_accepted")
            }
            fields[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            try require(!fixture.storedPolicyMatches(fields, item, identity: identity), "self_test_wrong_accessibility_accepted")
        }
    }
    try require(Item.ownerCanary.service != Item.testerControl.service, "self_test_services_collide")
    let statuses: [OSStatus] = [errSecSuccess, errSecItemNotFound, errSecMissingEntitlement,
                               errSecInteractionNotAllowed, errSecAuthFailed, errSecDuplicateItem, errSecParam]
    for expected in [errSecSuccess, errSecItemNotFound, errSecMissingEntitlement] {
        for actual in statuses {
            var accepted = true
            do { try checkStatus(actual, expected: expected) } catch { accepted = false }
            try require(accepted == (actual == expected), "self_test_status_validation_too_broad")
        }
    }
    try require(validDigest(digest(Data(repeating: 0, count: 32)))
                && !validDigest("fixture-key-v1") && !validDigest(String(repeating: "g", count: 64)),
                "self_test_digest_validation")
    emit(["status": "DISPOSABLE_ISOLATION_SELF_TEST_PASS", "keychain_operations": 0,
          "signed_isolation": "NOT_RUN", "capture_enabled": false])
}

@main
private struct KeychainIsolation {
    static func main() {
        do {
            let args = Array(CommandLine.arguments.dropFirst())
            if args == ["self-test"] { try selfTest(); return }
            guard let command = args.first,
                  (command == "owner-create" || command == "tester-exercise") && args.count == 2
                    || command == "owner-verify" && args.count == 3 else {
                throw Failure(reason: "usage_self-test_or_owner-create_TOKEN_or_tester-exercise_TOKEN_or_owner-verify_TOKEN_SHA256")
            }
            let fixture = try Fixture(args[1])
            if command == "owner-verify" { try require(validDigest(args[2]), "invalid_expected_canary_digest") }
            let identity = try Identity.current()
            try require(identity.role == (command == "tester-exercise" ? .tester : .owner), "command_requires_other_signed_role")
            let probe = Probe(fixture: fixture, identity: identity)
            switch command {
            case "owner-create": try probe.ownerCreate()
            case "owner-verify": try probe.ownerVerify(args[2])
            default: try probe.testerExercise()
            }
        } catch {
            emit(["status": "FAIL", "reason": (error as? Failure)?.reason ?? "unexpected_error",
                  "reset_attempted": false, "capture_enabled": false, "release_approved": false])
            exit(2)
        }
    }
}
