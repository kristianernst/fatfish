import Foundation
import InterviewProtocol
import Testing
@testable import FatfishInterview

private actor FixtureTransport: InterviewTransport {
    var replies: [Result<Data, InterviewIssue>]
    var routes: [OpenAIRoute] = []
    init(_ replies: [Result<Data, InterviewIssue>]) { self.replies = replies }

    func fetch(_ route: OpenAIRoute) async throws -> Data {
        routes.append(route)
        guard !replies.isEmpty else { throw InterviewIssue.unavailable }
        return try replies.removeFirst().get()
    }
}

@Suite("Optional interview · no live ChatGPT account")
struct InterviewRoundTripTests {
    private static let models = Data(#"{"models":[{"slug":"hidden","visibility":"internal","display_name":"Hidden"},{"slug":"sample-model","visibility":"list","display_name":"Sample"},{"slug":"second","visibility":"list","display_name":"Second"}]}"#.utf8)
    private static let complete = Data("""
    event: response.output_text.delta
    data: {"type":"response.output_text.delta","delta":"draft text"}

    event: response.completed
    data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning"},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Which rows should the export include?"}]}]}}

    """.utf8)
    private static let grant = "openid email resource.invoke chatgpt.tokens.use.direct"
    private static let now = Date(timeIntervalSince1970: 12345)

    private static func tokens(_ scope: String? = grant, duration: Int = 3600, refresh: String = "fixture") throws -> Data {
        var value: [String: Any] = ["access_token": "temporary", "refresh_token": refresh,
                                    "expires_in": duration, "token_type": "Bearer", "id_token": "synthetic"]
        value["scope"] = scope
        return try JSONSerialization.data(withJSONObject: value)
    }

    private func helper(_ folder: URL, transport: FixtureTransport) throws -> InterviewHelper {
        InterviewHelper(file: try AccountFile(folder: folder), transport: transport, authorize: { attempt in
            Grant(code: "sample", client: attempt.returningClient ?? "oaiapp_fixture",
                  redirect: "http://127.0.0.1:55678/auth/callback")
        }, now: { Self.now }, verify: { _, _, _, _, _ in Identity(subject: "one", email: "one@example.invalid") })
    }

    @Test func sameEmailRegistrationsStayDistinctAcrossSignOut() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let http = FixtureTransport([
            .success(try Self.tokens()), .success(Data()),
            .success(try Self.tokens()), .success(Data()),
            .success(Data()), .success(Self.models),
        ])
        var app = try helper(folder, transport: http)
        let first = await app.run(.signIn(account: nil))
        let original = try #require(first.selected)
        app.authorize = { _ in
            Grant(code: "other", client: "oaiapp_second", redirect: "http://127.0.0.1:55678/auth/callback")
        }
        app.verify = { _, _, _, _, _ in Identity(subject: "two", email: "one@example.invalid") }
        let second = await app.run(.signIn(account: nil))
        let other = try #require(second.selected)
        let labels = second.accounts.map(\.name)
        #expect(original != other && Set(labels).count == 2)
        let logout = await app.run(.signOut(account: original))
        #expect(logout.accounts.map(\.name) == labels)
        #expect(logout.accounts.map(\.state) == [.signedOut, .connected])
        #expect(await app.run(.models(account: other)).models.count == 2)
        #expect(await app.run(.models(account: original)).issue == .signIn)
    }

    @Test func signInRefreshAskSignOut() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let http = FixtureTransport([
            .success(try Self.tokens(duration: 45)), .success(Data()),
            .success(try Self.tokens(nil, refresh: "replacement")), .success(Self.models),
            .success(Self.complete), .success(Data()),
        ])
        let app = try helper(folder, transport: http)
        let initial = await app.run(.accounts)
        #expect(initial.accounts.isEmpty)
        #expect(await http.routes.isEmpty)
        let first = await app.run(.signIn(account: nil))
        let account = try #require(first.selected)
        #expect(first.accounts.first?.state == .connected)
        #expect(first.firstPlanUse)
        let models = await app.run(.models(account: account))
        #expect(models.models.map(\.id) == ["sample-model", "second"])
        let preview = InterviewPreview(text: "Export a filtered list")
        let answer = await app.run(.ask(account: account, model: "sample-model", preview: preview))
        #expect(answer.question == "Which rows should the export include?")
        let wire = String(decoding: try JSONEncoder().encode(answer), as: UTF8.self)
        #expect(!wire.contains("replacement") && !wire.contains("temporary") && !wire.contains("oaiapp_fixture"))
        let before = try app.file.load()
        #expect(before.connections.first?.session?.refresh == "replacement")
        let loggedOut = await app.run(.signOut(account: account))
        #expect(loggedOut.accounts.first?.state == .signedOut)
        let after = try app.file.load()
        #expect(after.host == before.host)
        #expect(after.connections.first?.clientID == "oaiapp_fixture")
        #expect(after.connections.first?.session == nil)
        let denied = await app.run(.ask(account: account, model: "sample-model", preview: preview))
        #expect(denied.issue == .signIn)
        let requests = await http.routes
        #expect(requests.count == 6)
        #expect(requests[2] == .token(["grant_type": "refresh_token", "resource": OpenAIRoute.resource,
                                       "refresh_token": "fixture", "client_id": "oaiapp_fixture"]))
        #expect(requests[5] == .revoke(["token": "replacement", "token_type_hint": "refresh_token",
                                       "client_id": "oaiapp_fixture"]))
    }

    @Test func onlyTheVerifiedIdentityOfASignedInRegistrationCanHintReauthorization() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let rotation = Data(#"{"token_type":"Bearer","access_token":"rotated","refresh_token":"never-in-browser","id_token":"unchecked","expires_in":3600}"#.utf8)
        let http = FixtureTransport([
            .success(try Self.tokens(duration: 45)), .success(Data()),
            .success(rotation), .success(Self.models), .success(Data()),
        ])
        var app = try helper(folder, transport: http)
        let login = await app.run(.signIn(account: nil))
        let id = try #require(login.selected)
        #expect(await app.run(.models(account: id)).models.count == 2)
        app.authorize = { attempt in
            let url = try attempt.authorizationURL(redirect: "http://127.0.0.1:55678/auth/callback")
            #expect(url.host == "auth.openai.com")
            #expect(url.absoluteString.contains("id_token_hint=synthetic"))
            #expect(!url.absoluteString.contains("unchecked"))
            #expect(!url.absoluteString.contains("never-in-browser"))
            #expect(!url.absoluteString.contains("rotated"))
            throw InterviewIssue.cancelled
        }
        #expect(await app.run(.signIn(account: id)).issue == .cancelled)
        #expect(await app.run(.signOut(account: id)).issue == nil)
        app.authorize = { attempt in
            let url = try attempt.authorizationURL(redirect: "http://127.0.0.1:55678/auth/callback")
            #expect(!url.absoluteString.contains("id_token_hint"))
            throw InterviewIssue.cancelled
        }
        #expect(await app.run(.signIn(account: id)).issue == .cancelled)
        #expect(await app.run(.signIn(account: nil)).issue == .cancelled)
    }

    @Test func registrationSurvivesExpiredCodeWithoutAuthorizingAnything() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let http = FixtureTransport([.failure(.signIn), .success(try Self.tokens()), .success(Data())])
        var app = try helper(folder, transport: http)
        let pending = await app.run(.signIn(account: nil))
        let id = try #require(pending.selected)
        #expect(pending.accounts.first?.state == .signedOut)
        #expect(pending.issue == .signIn)
        #expect(await app.run(.models(account: id)).issue == .signIn)
        #expect(await http.routes.count == 1)
        let host = try app.file.load().host
        app.authorize = { attempt in
            #expect(attempt.host == host)
            #expect(attempt.returningClient == "oaiapp_fixture")
            return Grant(code: "fresh", client: "oaiapp_fixture", redirect: "http://127.0.0.1:53655/auth/callback")
        }
        let retry = await app.run(.signIn(account: id))
        #expect(retry.selected == id && retry.accounts.count == 1 && retry.firstPlanUse)
    }

    @Test func firstPlanWelcomeFollowsConsentAndSurvivesSignOut() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let http = FixtureTransport([
            .success(try Self.tokens("openid profile")), .success(Data()),
            .success(try Self.tokens()), .success(Data()), .success(Data()),
            .success(try Self.tokens()), .success(Data()),
        ])
        let app = try helper(folder, transport: http)
        let pending = await app.run(.signIn(account: nil))
        let id = try #require(pending.selected)
        #expect(!pending.firstPlanUse)
        let granted = await app.run(.signIn(account: id))
        #expect(granted.firstPlanUse)
        #expect(await app.run(.signOut(account: id)).issue == nil)
        let returning = await app.run(.signIn(account: id))
        #expect(returning.accounts.first?.state == .connected)
        #expect(!returning.firstPlanUse)
    }

    @Test func signInAloneDoesNotGrantPlanAccessOrPermitSending() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let http = FixtureTransport([.success(try Self.tokens("openid profile")), .success(Data()),
                                     .success(try Self.tokens()), .success(Data()), .failure(.signIn)])
        var app = try helper(folder, transport: http)
        let login = await app.run(.signIn(account: nil))
        let selected = try #require(login.selected)
        #expect(login.issue == .permission)
        #expect(login.accounts.first?.state == .needsPermission)
        let attempt = await app.run(.ask(account: selected, model: "sample-model", preview: .init(text: "Example")))
        #expect(attempt.issue == .permission)
        #expect(await http.routes.count == 2)
        app.verify = { _, _, _, _, _ in Identity(subject: "other", email: nil) }
        let changed = await app.run(.signIn(account: selected))
        #expect(changed.issue == .wrongAccount)
        #expect(try app.file.load().connections.first?.subject == "one")
        let logout = await app.run(.signOut(account: selected))
        #expect(logout.issue == .remoteSignOut)
        #expect(try app.file.load().connections.first?.session == nil)
    }

    @Test func revokedPermissionOnRefreshAndBadInputFailWithoutInference() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let http = FixtureTransport([.success(try Self.tokens(duration: 20)), .success(Data()),
                                     .success(try Self.tokens("openid"))])
        let app = try helper(folder, transport: http)
        let first = await app.run(.signIn(account: nil))
        let id = try #require(first.selected)
        let malformed = await app.run(.ask(account: id, model: "one", preview: .init(text: "item", picture: Data([1]))))
        #expect(malformed.issue == .invalidPreview)
        #expect(await http.routes.count == 2)
        let ask = await app.run(.ask(account: id, model: "one", preview: .init(text: "Export")))
        #expect(ask.issue == .permission)
        #expect(await http.routes.count == 3)
    }

    @Test func previewIsTheOnlyInputAndPicturesAreOptIn() throws {
        for picture: Data? in [nil, Data([137, 80, 78, 71, 13, 10, 26, 10, 1])] {
            let item = InterviewPreview(text: "Only this text", picture: picture)
            let data = try FollowUp.body(model: "sample-model", preview: item)
            let params = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
            #expect(Set(params.keys) == ["input", "instructions", "store", "stream", "model"])
            #expect(params["store"] as? Bool == false)
            #expect(params["stream"] as? Bool == true)
            let input = try #require(params["input"] as? [[String: Any]])
            #expect(input.count == 1)
            let content = try #require(input[0]["content"] as? [[String: String]])
            #expect(content.first == ["type": "input_text", "text": item.text])
            #expect(content.count == (picture == nil ? 1 : 2))
            if let picture { #expect(content[1]["image_url"] == "data:image/png;base64," + picture.base64EncodedString()) }
        }
        let tooLong = String(repeating: "☀", count: 1600)
        #expect(!InterviewPreview(text: tooLong).valid)
        #expect(!InterviewPreview(text: "\n ").valid)
    }

    @Test func incompleteRefusedAndNonTextResultsCannotBecomeQuestions() throws {
        let sample = String(decoding: Self.complete, as: UTF8.self)
        for raw in [
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Which rows?\"}\n\n",
            sample.replacingOccurrences(of: "completed", with: "incomplete"),
            sample.replacingOccurrences(of: "output_text", with: "refusal"),
            sample.replacingOccurrences(of: "message", with: "function_call"),
            sample.replacingOccurrences(of: "Which", with: "Visit https://example.invalid"),
            sample.replacingOccurrences(of: "Which", with: "Are you sure? Which"),
            sample.replacingOccurrences(of: "Which", with: "Share your API_key. Which"),
            sample.replacingOccurrences(of: "Which", with: "What is your password for"),
            sample.replacingOccurrences(of: "include?", with: "include."),
            sample + "\ndata: {\"type\":\"error\"}\n",
        ] {
            #expect(throws: InterviewIssue.noQuestion) { try FollowUp.question(Data(raw.utf8)) }
        }
        let translated = sample.replacingOccurrences(of: "Which rows should the export include?", with: "应导出哪些行？")
        #expect(try FollowUp.question(Data(translated.utf8)) == "应导出哪些行？")
        #expect(throws: InterviewIssue.limit) { try OpenAIRoute.keys.validate(status: 429) }
        #expect(throws: InterviewIssue.unavailable) { try OpenAIRoute.keys.validate(status: 302) }
    }
}
