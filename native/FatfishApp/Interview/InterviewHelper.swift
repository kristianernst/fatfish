import Darwin
import Foundation
import InterviewProtocol

private struct TokenResponse: Decodable {
    let access_token: String
    let token_type: String
    let refresh_token, scope, id_token: String?
    let expires_in: TimeInterval

    func session(now: Date, previous: Connection.Session? = nil) throws -> Connection.Session {
        func valid(_ token: String) -> Bool {
            !token.isEmpty && token.utf8.count <= 64 * 1_024 && token.utf8.allSatisfy { (33...126).contains($0) }
        }
        guard token_type.lowercased() == "bearer", valid(access_token),
              let refresh = refresh_token ?? previous?.refresh, valid(refresh),
              expires_in > 0, expires_in <= 31 * 86_400 else { throw InterviewIssue.verification }
        let scopes = scope.map { Set($0.split(separator: " ").map(String.init)) } ?? previous?.scopes ?? []
        // A refresh response may contain an unverified ID token. Keep the
        // last identity verified during interactive sign-in, even if expired.
        return Connection.Session(access: access_token, refresh: refresh,
                                  expires: now.addingTimeInterval(expires_in), scopes: scopes,
                                  idTokenHint: previous?.idTokenHint)
    }
}

/// One operation, no resident process and no periodic refresh. Only the explicit
/// question action can send any of the person's material to the Responses API.
struct InterviewHelper {
    let file: AccountFile
    let transport: any InterviewTransport
    var authorize: (SignIn) async throws -> Grant = SignIn.browser
    var now: () -> Date = Date.init
    var verify = Identity.verify

    func run(_ request: InterviewRequest) async -> InterviewReply {
        var accounts: Accounts
        do { accounts = try file.load() }
        catch { return InterviewReply(issue: .storage) }
        do {
            switch request {
            case .accounts:
                return accounts.reply()
            case .signIn(let selected):
                return try await login(selected, accounts: &accounts)
            case .signOut(let selected):
                return try await logout(selected, accounts: &accounts)
            case .models(let selected):
                let access = try await credential(selected, accounts: &accounts)
                let data = try await transport.fetch(.models(bearer: access))
                return try accounts.reply(selected: selected, models: FollowUp.models(data))
            case .ask(let selected, let model, let preview):
                let body = try FollowUp.body(model: model, preview: preview)
                let access = try await credential(selected, accounts: &accounts)
                let data = try await transport.fetch(.question(bearer: access, body: body))
                return try accounts.reply(selected: selected, question: FollowUp.question(data))
            }
        } catch let issue as InterviewIssue {
            return accounts.reply(issue: issue)
        } catch {
            return accounts.reply(issue: .unavailable)
        }
    }

    private func login(_ selected: UUID?, accounts: inout Accounts) async throws -> InterviewReply {
        let returning = try selected.map { try accounts.find($0) }
        guard returning != nil || accounts.connections.count < 16 else { throw InterviewIssue.storage }
        try file.save(accounts) // Persist the installation ID before leaving the app.
        let connection = returning.map { accounts.connections[$0] }
        let attempt = SignIn(host: accounts.host, returningClient: connection?.clientID,
                             idTokenHint: connection?.session?.idTokenHint)
        let grant = try await authorize(attempt)
        let index: Int
        if let returning {
            guard grant.client == accounts.connections[returning].clientID else { throw InterviewIssue.wrongAccount }
            index = returning
        } else {
            guard !accounts.connections.contains(where: { $0.clientID == grant.client }) else {
                throw InterviewIssue.wrongAccount
            }
            index = accounts.connections.count
            accounts.connections.append(Connection(id: UUID(), clientID: grant.client))
            // Retain the issued registration even when the code expires.
            try file.save(accounts)
        }
        let response: TokenResponse
        do {
            response = try await token(attempt.exchange(grant))
        } catch let issue as InterviewIssue where returning == nil {
            // The browser issued a client ID even if the one-use code expired.
            // Keep the new, signed-out slot selected for an explicit retry.
            return accounts.reply(selected: accounts.connections[index].id, issue: issue)
        }
        guard let jwt = response.id_token else { throw InterviewIssue.verification }
        let keys = try await transport.fetch(.keys)
        let identity = try verify(jwt, keys, grant.client, attempt.nonce, now())
        if let subject = accounts.connections[index].subject, subject != identity.subject {
            throw InterviewIssue.wrongAccount
        }
        var session = try response.session(now: now())
        session.idTokenHint = jwt
        accounts.connections[index].subject = identity.subject
        accounts.connections[index].email = identity.email
        accounts.connections[index].session = session
        let firstPlanUse = session.permitsQuestions && accounts.connections[index].hasWelcomed != true
        if firstPlanUse { accounts.connections[index].hasWelcomed = true }
        try file.save(accounts)
        return accounts.reply(selected: accounts.connections[index].id,
                              issue: session.permitsQuestions ? nil : .permission, firstPlanUse: firstPlanUse)
    }

    private func logout(_ id: UUID, accounts: inout Accounts) async throws -> InterviewReply {
        let i = try accounts.find(id)
        let account = accounts.connections[i]
        guard let session = account.session else { return accounts.reply() }
        let revoke = OpenAIRoute.revoke(["token": session.refresh, "token_type_hint": "refresh_token",
                                         "client_id": account.clientID])
        var revoked = false
        for attempt in 0..<2 {
            do {
                revoked = try await transport.fetch(revoke).isEmpty
                break
            } catch InterviewIssue.offline where attempt == 0 {
                try? await Task.sleep(for: .milliseconds(300))
            } catch { break }
        }
        accounts.connections[i].session = nil
        try file.save(accounts)
        return accounts.reply(selected: id, issue: revoked ? nil : .remoteSignOut)
    }

    private func credential(_ id: UUID, accounts: inout Accounts) async throws -> String {
        let i = try accounts.find(id)
        let account = accounts.connections[i]
        guard account.subject != nil, var session = account.session else { throw InterviewIssue.signIn }
        guard session.permitsQuestions else { throw InterviewIssue.permission }
        if session.expires.timeIntervalSince(now()) <= 90 {
            let response = try await token(.token(["grant_type": "refresh_token",
                                                    "client_id": account.clientID,
                                                    "refresh_token": session.refresh,
                                                    "resource": OpenAIRoute.resource]))
            session = try response.session(now: now(), previous: session)
            accounts.connections[i].session = session
            try file.save(accounts)
            guard session.permitsQuestions else { throw InterviewIssue.permission }
        }
        return session.access
    }

    private func token(_ route: OpenAIRoute) async throws -> TokenResponse {
        let data = try await transport.fetch(route)
        guard let value = try? JSONDecoder().decode(TokenResponse.self, from: data) else {
            throw InterviewIssue.verification
        }
        return value
    }
}

@main
enum InterviewProcess {
    static func main() async {
        umask(0o077)
        let reply: InterviewReply
        do {
            var data = Data()
            while let part = try FileHandle.standardInput.read(upToCount: 65_536), !part.isEmpty {
                guard data.count + part.count <= InterviewRequest.maxInputBytes else {
                    throw InterviewIssue.invalidPreview
                }
                data.append(part)
            }
            let request = try JSONDecoder().decode(InterviewRequest.self, from: data)
            let folder = URL.applicationSupportDirectory.appending(path: "org.fatfish.Interview", directoryHint: .isDirectory)
            let file = try AccountFile(folder: folder)
            reply = await InterviewHelper(file: file, transport: OpenAITransport()).run(request)
        } catch let issue as InterviewIssue {
            reply = InterviewReply(issue: issue)
        } catch {
            reply = InterviewReply(issue: .unavailable)
        }
        // Never echo raw HTTP, tokens, authorization URLs or process errors.
        if let data = try? JSONEncoder().encode(reply) {
            try? FileHandle.standardOutput.write(contentsOf: data)
        }
    }
}
