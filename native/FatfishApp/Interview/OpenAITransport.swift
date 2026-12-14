import Foundation
import InterviewProtocol

/// This is the helper's entire outbound surface. Neither the app nor a callback
/// can supply a host, redirect a bearer token, change the route or add headers.
enum OpenAIRoute: Equatable, Sendable {
    static let issuer = "https://auth.openai.com"
    static let resource = "https://api.openai.com/v1"
    static let authorize = issuer + "/api/accounts/authorize"

    case keys
    case token([String: String])
    case revoke([String: String])
    case models(bearer: String)
    case question(bearer: String, body: Data)

    var limit: Int {
        switch self {
        case .models: 4 * 1_024 * 1_024
        case .question: 512 * 1_024
        default: 128 * 1_024
        }
    }

    static func encoded(_ pairs: [String: String]) -> String {
        let safe = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        return pairs.keys.sorted().map { key in
            let value = pairs[key]!.addingPercentEncoding(withAllowedCharacters: safe)!
            return key + "=" + value
        }.joined(separator: "&")
    }

    var request: URLRequest {
        let path: String = switch self {
        case .keys: Self.issuer + "/.well-known/jwks.json"
        case .token: Self.issuer + "/api/accounts/oauth/token"
        case .revoke: Self.issuer + "/api/accounts/oauth/revoke"
        case .models: Self.resource + "/models"
        case .question: Self.resource + "/responses"
        }
        var result = URLRequest(url: URL(string: path)!)
        result.setValue("application/json", forHTTPHeaderField: "Accept")
        result.httpShouldHandleCookies = false
        switch self {
        case .keys: break
        case .token(let fields), .revoke(let fields):
            result.httpMethod = "POST"
            result.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
            result.httpBody = Data(Self.encoded(fields).utf8)
        case .models(let access):
            result.setValue("Bearer " + access, forHTTPHeaderField: "Authorization")
        case .question(let access, let body):
            result.httpMethod = "POST"
            result.setValue("Bearer " + access, forHTTPHeaderField: "Authorization")
            result.setValue("text/event-stream", forHTTPHeaderField: "Accept")
            result.setValue("application/json", forHTTPHeaderField: "Content-Type")
            result.httpBody = body
        }
        return result
    }

    func validate(status: Int) throws {
        switch status {
        case 200: return
        case 429: throw InterviewIssue.limit
        case 401: throw InterviewIssue.signIn
        case 403: throw InterviewIssue.permission
        case 400, 404:
            if case .question = self { throw InterviewIssue.missingModel }
            throw InterviewIssue.signIn
        case 500...599: throw InterviewIssue.offline
        default: throw InterviewIssue.unavailable
        }
    }
}

protocol InterviewTransport: Sendable {
    func fetch(_ route: OpenAIRoute) async throws -> Data
}

private final class BlockRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

struct OpenAITransport: InterviewTransport {
    func fetch(_ route: OpenAIRoute) async throws -> Data {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        config.httpShouldSetCookies = false
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        config.timeoutIntervalForRequest = 20
        config.timeoutIntervalForResource = 60
        let session = URLSession(configuration: config, delegate: BlockRedirects(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        do {
            let (bytes, response) = try await session.bytes(for: route.request)
            guard let http = response as? HTTPURLResponse else { throw InterviewIssue.unavailable }
            try route.validate(status: http.statusCode)
            let limit = route.limit
            guard http.expectedContentLength <= limit else { throw InterviewIssue.unavailable }
            var body = Data()
            for try await byte in bytes {
                guard body.count < limit else { throw InterviewIssue.unavailable }
                body.append(byte)
            }
            return body
        } catch let issue as InterviewIssue {
            throw issue
        } catch {
            throw InterviewIssue.offline
        }
    }
}
