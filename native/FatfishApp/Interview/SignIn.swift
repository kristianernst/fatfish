import AppKit
import CryptoKit
import Foundation
import InterviewProtocol

struct Grant: Equatable, Sendable {
    let code: String
    let client: String
    let redirect: String
}

struct SignIn: Sendable {
    let host: UUID
    let returningClient: String?
    var idTokenHint: String?
    let verifier = random()
    let state = random()
    let nonce = random()

    private static func random() -> String {
        var rng = SystemRandomNumberGenerator()
        return Data((0..<32).map { _ in UInt8.random(in: .min ... .max, using: &rng) }).base64URL
    }

    func authorizationURL(redirect: String) throws -> URL {
        var parameters = [
            "client_id": returningClient ?? "dynamic_agent_client",
            "ext_agent_host_id": "urn:uuid:" + host.uuidString.lowercased(),
            "scope": "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
            "resource": OpenAIRoute.resource, "response_type": "code", "redirect_uri": redirect,
            "state": state, "nonce": nonce, "code_challenge_method": "S256",
            "code_challenge": Data(SHA256.hash(data: Data(verifier.utf8))).base64URL,
        ]
        if returningClient == nil {
            parameters["agent_name_hint"] = "Fatfish"
        } else if let idTokenHint {
            parameters["id_token_hint"] = idTokenHint
        }
        guard let url = URL(string: OpenAIRoute.authorize + "?" + OpenAIRoute.encoded(parameters)) else {
            throw InterviewIssue.unavailable
        }
        return url
    }

    func exchange(_ authorization: Grant) -> OpenAIRoute {
        .token(["grant_type": "authorization_code", "client_id": authorization.client,
                "code": authorization.code, "code_verifier": verifier,
                "redirect_uri": authorization.redirect, "resource": OpenAIRoute.resource])
    }

    /// Ignore unrelated local traffic. Only a response for this exact attempt
    /// can signal refusal or supply a code. Never trust a callback's scope.
    func callback(_ headers: String, port: UInt16) throws -> Grant? {
        let lines = headers.components(separatedBy: "\r\n")
        let words = lines[0].split(separator: " ")
        let hosts = lines.dropFirst().filter { $0.lowercased().hasPrefix("host:") }
        guard words.count == 3, words[0] == "GET", words[2].hasPrefix("HTTP/1."),
              hosts.count == 1, hosts[0].dropFirst(5).trimmingCharacters(in: .whitespaces) == "127.0.0.1:\(port)",
              words[1].hasPrefix("/auth/callback?"), !words[1].contains("#"),
              let components = URLComponents(string: String(words[1])),
              let query = components.queryItems else { return nil }
        var values: [String: String] = [:]
        for item in query {
            guard values[item.name] == nil else { return nil }
            values[item.name] = item.value ?? ""
        }
        guard values["state"] == state else { return nil }
        if let error = values["error"] {
            throw error == "access_denied" ? InterviewIssue.cancelled : InterviewIssue.signIn
        }
        guard let code = values["code"], !code.isEmpty, code.utf8.count <= 4_096,
              let issued = values["client_id"] ?? returningClient, issued.hasPrefix("oaiapp_"),
              (8...256).contains(issued.utf8.count),
              issued.utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0)
                  || (97...122).contains($0) || $0 == 45 || $0 == 95 }),
              returningClient == nil || issued == returningClient else { throw InterviewIssue.verification }
        return Grant(code: code, client: issued, redirect: Loopback.redirect(port))
    }

    static func browser(_ attempt: SignIn) async throws -> Grant {
        let listener = try Loopback()
        let url = try attempt.authorizationURL(redirect: Loopback.redirect(listener.port))
        let opened = await MainActor.run { NSWorkspace.shared.open(url) }
        guard opened else { throw InterviewIssue.unavailable }
        return try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(with: Result { try listener.wait(for: attempt) })
            }
        }
    }
}

/// A single-use IPv4 callback bound to loopback before opening the system browser.
/// Closing the helper also closes the listener. There is no app URL handler for codes.
private final class Loopback: Sendable {
    let port: UInt16
    private let fd: Int32

    static func redirect(_ port: UInt16) -> String { "http://127.0.0.1:\(port)/auth/callback" }

    init() throws {
        let socketFD = socket(AF_INET, SOCK_STREAM, 0)
        guard socketFD >= 0 else { throw InterviewIssue.unavailable }
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_addr.s_addr = inet_addr("127.0.0.1")
        var count = socklen_t(MemoryLayout<sockaddr_in>.size)
        let ready = withUnsafeMutablePointer(to: &addr) { p in
            p.withMemoryRebound(to: sockaddr.self, capacity: 1) { address in
                bind(socketFD, address, count) == 0 && listen(socketFD, 4) == 0
                    && getsockname(socketFD, address, &count) == 0
                    && fcntl(socketFD, F_SETFL, O_NONBLOCK) == 0
            }
        }
        guard ready, addr.sin_port != 0 else {
            close(socketFD)
            throw InterviewIssue.unavailable
        }
        fd = socketFD
        port = UInt16(bigEndian: addr.sin_port)
    }

    deinit { close(fd) }

    func wait(for attempt: SignIn) throws -> Grant {
        let deadline = ContinuousClock.now.advanced(by: .seconds(180))
        while ContinuousClock.now < deadline {
            var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
            guard poll(&pfd, 1, 500) > 0 else { continue }
            let peer = accept(fd, nil, nil)
            guard peer >= 0 else { continue }
            defer { close(peer) }
            guard let raw = readHeader(peer) else { continue }
            do {
                guard let grant = try attempt.callback(raw, port: port) else {
                    reply(peer, ok: false)
                    continue
                }
                reply(peer, ok: true)
                return grant
            } catch {
                reply(peer, ok: false)
                throw error
            }
        }
        throw InterviewIssue.timedOut
    }

    private func readHeader(_ peer: Int32) -> String? {
        guard fcntl(peer, F_SETFL, O_NONBLOCK) == 0 else { return nil }
        var noSignal: Int32 = 1
        guard setsockopt(peer, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size)) == 0 else {
            return nil
        }
        var input = Data()
        var buffer = [UInt8](repeating: 0, count: 2_048)
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        while input.count < 16_384, ContinuousClock.now < deadline {
            var pfd = pollfd(fd: peer, events: Int16(POLLIN), revents: 0)
            guard poll(&pfd, 1, 500) > 0 else { return nil }
            let count = recv(peer, &buffer, buffer.count, 0)
            guard count > 0 else { return nil }
            input.append(contentsOf: buffer.prefix(count))
            if let end = input.range(of: Data("\r\n\r\n".utf8)) {
                return String(data: input[..<end.lowerBound], encoding: .utf8)
            }
        }
        return nil
    }

    private func reply(_ peer: Int32, ok: Bool) {
        let body = ok ? "Return to Fatfish to finish signing in." : "This sign-in did not complete. Return to Fatfish."
        let status = ok ? "200 OK" : "400 Bad Request"
        let message = "HTTP/1.1 \(status)\r\nContent-Type: text/plain; charset=utf-8\r\n"
            + "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\n"
            + "Connection: close\r\nContent-Length: \(body.utf8.count)\r\n\r\n\(body)"
        _ = message.withCString { send(peer, $0, message.utf8.count, 0) }
    }
}
