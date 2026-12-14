import Foundation

/// One request per helper process. No URLs, file paths, ambient context or credentials
/// cross the pipe. Only .ask carries the approved excerpt and optional picture.
public enum InterviewRequest: Codable, Sendable, Equatable {
    case accounts
    case signIn(account: UUID?)
    case signOut(account: UUID)
    case models(account: UUID)
    case ask(account: UUID, model: String, preview: InterviewPreview)

    public static let maxInputBytes = 9 * 1_024 * 1_024
}

public struct InterviewPreview: Codable, Sendable, Equatable {
    public static let maxTextBytes = 4_096
    public static let maxPictureBytes = 6 * 1_024 * 1_024
    public let text: String
    public let picture: Data?

    public init(text: String, picture: Data? = nil) {
        self.text = text
        self.picture = picture
    }

    public var valid: Bool {
        guard text.utf8.count <= Self.maxTextBytes,
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        guard let picture else { return true }
        return picture.count <= Self.maxPictureBytes && picture.starts(with: [137, 80, 78, 71, 13, 10, 26, 10])
    }
}

public struct InterviewAccount: Identifiable, Codable, Hashable, Sendable {
    public enum State: String, Codable, Sendable { case signedOut, needsPermission, connected }
    public let id: UUID
    public let name: String
    public let state: State

    public init(id: UUID, name: String, state: State) {
        self.id = id
        self.name = name
        self.state = state
    }
}

public struct InterviewModel: Identifiable, Codable, Hashable, Sendable {
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

public enum InterviewIssue: String, Codable, Error, Sendable {
    case cancelled, unavailable, busy, signIn, permission, wrongAccount, verification, storage
    case offline, limit, missingModel, invalidPreview, noQuestion, remoteSignOut, timedOut
}

public struct InterviewReply: Codable, Sendable, Equatable {
    public let accounts: [InterviewAccount]
    public let selected: UUID?
    public let models: [InterviewModel]
    public let question: String?
    public let issue: InterviewIssue?
    public let firstPlanUse: Bool

    public init(accounts: [InterviewAccount] = [], selected: UUID? = nil,
                models: [InterviewModel] = [], question: String? = nil, issue: InterviewIssue? = nil,
                firstPlanUse: Bool = false) {
        self.accounts = accounts
        self.selected = selected
        self.models = models
        self.question = question
        self.issue = issue
        self.firstPlanUse = firstPlanUse
    }
}
