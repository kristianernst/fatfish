import CryptoKit
import Foundation
import InterviewProtocol
import Testing
@testable import FatfishInterview

@Suite("Sign in with ChatGPT · synthetic only")
struct InterviewTests {
    @Test func initialAndReturningSignInBindTheHostClientAndAttempt() throws {
        let host = UUID()
        let login = SignIn(host: host, returningClient: nil)
        let redirect = "http://127.0.0.1:55372/auth/callback"
        let url = try login.authorizationURL(redirect: redirect)
        let fields = Dictionary(uniqueKeysWithValues:
            URLComponents(url: url, resolvingAgainstBaseURL: false)!.queryItems!.map { ($0.name, $0.value!) })
        #expect(url.host == "auth.openai.com")
        #expect(fields["client_id"] == "dynamic_agent_client")
        #expect(fields["response_type"] == "code")
        #expect(fields["agent_name_hint"] == "Fatfish")
        #expect(fields["ext_agent_host_id"] == "urn:uuid:" + host.uuidString.lowercased())
        #expect(fields["code_challenge"] == Data(SHA256.hash(data: Data(login.verifier.utf8))).base64URL)
        #expect(fields["code_challenge_method"] == "S256")
        #expect(fields["resource"] == "https://api.openai.com/v1")
        #expect(fields["redirect_uri"] == redirect)
        #expect(fields["scope"]?.contains("chatgpt.tokens.use.direct") == true)
        #expect(!url.absoluteString.contains(login.verifier))
        let again = SignIn(host: host, returningClient: "oaiapp_first")
        let next = try again.authorizationURL(redirect: redirect)
        #expect(!next.absoluteString.contains("agent_name_hint"))
        #expect(next.absoluteString.contains("client_id=oaiapp_first"))
        #expect(again.verifier != login.verifier && again.state != login.state && again.nonce != login.nonce)
        let route = login.exchange(Grant(code: "a+b&c", client: "oaiapp_test", redirect: redirect)).request
        let post = String(decoding: try #require(route.httpBody), as: UTF8.self)
        #expect(route.httpMethod == "POST")
        #expect(route.url?.absoluteString == "https://auth.openai.com/api/accounts/oauth/token")
        #expect(post.contains("code=a%2Bb%26c"))
        #expect(post.contains("client_id=oaiapp_test"))
        #expect(post.contains("code_verifier=" + login.verifier))
        #expect(!post.contains("client_secret"))
        #expect(!post.contains("dynamic_agent_client"))
    }

    @Test func callbackOnlyAcceptsThisLoopbackGrant() throws {
        let first = SignIn(host: UUID(), returningClient: nil)
        let again = SignIn(host: first.host, returningClient: "oaiapp_saved")
        func request(_ query: String, host: String = "127.0.0.1:43129") -> String {
            "GET /auth/callback?\(query) HTTP/1.1\r\nHost: \(host)\r\n\r\n"
        }
        let query = "state=\(first.state)&code=a%2Bb&client_id=oaiapp_test"
        let grant = try first.callback(request(query), port: 43129)
        #expect(grant == Grant(code: "a+b", client: "oaiapp_test", redirect: "http://127.0.0.1:43129/auth/callback"))
        #expect(try first.callback(request(query + "&state=other"), port: 43129) == nil)
        #expect(try first.callback(request(query + "&client_id=bad"), port: 43129) == nil)
        #expect(try first.callback(request(query, host: "localhost:43129"), port: 43129) == nil)
        #expect(try first.callback(request(query), port: 43130) == nil)
        #expect(try first.callback(request("state=unrelated&error=access_denied"), port: 43129) == nil)
        #expect(throws: InterviewIssue.cancelled) {
            try first.callback(request("state=\(first.state)&error=access_denied"), port: 43129)
        }
        #expect(throws: InterviewIssue.verification) {
            try first.callback(request("state=\(first.state)&code=abc&client_id=dynamic_agent_client"), port: 43129)
        }
        #expect(try again.callback(request("state=\(again.state)&code=abc"), port: 43129)?.client == "oaiapp_saved")
        #expect(throws: InterviewIssue.verification) {
            try again.callback(request("state=\(again.state)&code=abc&client_id=oaiapp_other"), port: 43129)
        }
    }

    @Test func verifyIssuerSignatureAndClaims() throws {
        // Fixed synthetic signed assertion. The private key was discarded.
        let jwt = "eyJraWQiOiJ0ZXN0IiwiYWxnIjoiUlMyNTYifQ.eyJub25jZSI6InNhbXBsZSIsImlzcyI6Imh0dHBzOi8vYXV0aC5vcGVuYWkuY29tIiwic3ViIjoidGVzdC1wZXJzb24iLCJhdWQiOlsib2FpYXBwX3Rlc3QiXSwiaWF0IjoxNzU1MDAwMDAwLCJleHAiOjE3NTUwMDM1MDAsImVtYWlsIjoiZXhhbXBsZUBleGFtcGxlLmludmFsaWQiLCJlbWFpbF92ZXJpZmllZCI6dHJ1ZX0.Gzt4077IFZqAPHj1QGPioZRUcMPI1Meg2MiDwJXQZwneyVbhkteJRJl2MPUEVEhQZlPS8wUqtJJujH93Lrz6TxJqZDqUeSopelcbgY8SsP9Vvrwm9FqZG8oU_I99nIf3wJiBMpSX-S3z7beO9Ldqg5x978aOzlKTI2MygI7dtqm0mwk8Gc6r4GTkTfF5iCEAhxVs9Xls6NO29GV7Bxvu2ICnKmAPGxcAGz2fDiFKMyBucksd1ZVfLF7tE1ufDq_GdD9MaYFIb4hTbpaAZxQ9o03BOtlUicol-aByHRZ3RRgtXu4iX3Vf90HPjYE3JP2u5J5JGIEkIF59XAzifkj97Q"
        let keys = Data(#"{"keys":[{"kid":"test","kty":"RSA","n":"xfmoSR33aUu_K_rYVbltBKJK1vKg5tgJlX0vjEhkCB0DQ4mVtUKapxEkAqLoW35ZMcpZbqTzgKzIGfHy8gy4aflPaWsNm0l8BrakEh43H_YCrkeJPKOmtc_ydPPsPq6DwMw5q5KZlgN9ndO4Oc9GC37aSWjBYybFSUBYKZq26OZwWE5wYk-6Rji6RzflGJnAoyn9h_65P1oWT6qNEJREiZUaO9fJir7dEPCm97twKqydNazHdd5c6XnzkMvd93rGZYhcf7aAEPChXS7NDTXnrf4vN7_dxQkRPjpss6m5mnkInHDeOS6Hn1kRheAf-IwCwKwHMS52-8J_G0aoVTitTw","e":"AQAB"}]}"#.utf8)
        let now = Date(timeIntervalSince1970: 1_755_000_100)
        let good = try Identity.verify(jwt, keys: keys, client: "oaiapp_test", nonce: "sample", now: now)
        #expect(good == Identity(subject: "test-person", email: "example@example.invalid"))
        for (client, nonce, time) in [("oaiapp_other", "sample", now), ("oaiapp_test", "other", now),
                                      ("oaiapp_test", "sample", now.addingTimeInterval(3500))] {
            #expect(throws: InterviewIssue.verification) {
                try Identity.verify(jwt, keys: keys, client: client, nonce: nonce, now: time)
            }
        }
        var pieces = jwt.components(separatedBy: ".")
        pieces[1] = Data(#"{"nonce":"sample"}"#.utf8).base64URL
        #expect(throws: InterviewIssue.verification) {
            try Identity.verify(pieces.joined(separator: "."), keys: keys, client: "oaiapp_test", nonce: "sample", now: now)
        }
    }

    @Test func fileIsPrivateSerializedAndRejectsUnsafeState() throws {
        let base = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: base) }
        let stored = Accounts(host: UUID())
        do {
            let file = try AccountFile(folder: base)
            try file.save(stored)
            #expect(try file.load().host == stored.host)
            #expect(throws: InterviewIssue.busy) { _ = try AccountFile(folder: base) }
            try withExtendedLifetime(file) {
                let item = base.appending(path: "accounts.json")
                let permissions = try FileManager.default.attributesOfItem(atPath: item.path)
                #expect(permissions[.posixPermissions] as? Int == 0o600)
                try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: item.path)
                #expect(throws: InterviewIssue.storage) { try file.load() }
                try FileManager.default.removeItem(at: item)
                try FileManager.default.createSymbolicLink(at: item, withDestinationURL: base)
                #expect(throws: InterviewIssue.storage) { try file.load() }
            }
        }
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: base.path)
        #expect(throws: InterviewIssue.storage) { _ = try AccountFile(folder: base) }
    }
}
