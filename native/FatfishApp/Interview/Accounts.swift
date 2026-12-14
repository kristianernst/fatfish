import Darwin
import Foundation
import InterviewProtocol

struct Connection: Codable, Sendable {
    let id: UUID
    let clientID: String
    var subject: String?
    var email: String?
    var session: Session?
    var hasWelcomed: Bool?

    struct Session: Codable, Sendable {
        let access: String
        let refresh: String
        let expires: Date
        let scopes: Set<String>
        // Only a previously verified identity may preselect an account. Keep
        // it in the session so signing out erases it with the other tokens.
        var idTokenHint: String?

        var permitsQuestions: Bool {
            scopes.isSuperset(of: ["resource.invoke", "chatgpt.tokens.use.direct"])
        }
    }

    func summary(number: Int, distinguish: Bool) -> InterviewAccount {
        let label: String
        if let email {
            label = distinguish ? "Account \(number) · \(email)" : email
        } else {
            label = "Account \(number)"
        }
        let state: InterviewAccount.State = if let session {
            session.permitsQuestions ? .connected : .needsPermission
        } else {
            .signedOut
        }
        return InterviewAccount(id: id, name: label, state: state)
    }
}

struct Accounts: Codable, Sendable {
    let host: UUID
    var connections: [Connection] = []

    func find(_ id: UUID) throws -> Int {
        guard let index = connections.firstIndex(where: { $0.id == id }) else {
            throw InterviewIssue.signIn
        }
        return index
    }

    func reply(selected: UUID? = nil, models: [InterviewModel] = [], question: String? = nil,
               issue: InterviewIssue? = nil, firstPlanUse: Bool = false) -> InterviewReply {
        // Registrations are retained on sign-out. Their order stays stable
        // even when two distinct accounts have the same verified email.
        let counts = Dictionary(grouping: connections, by: { $0.email?.lowercased() }).mapValues(\.count)
        let profiles = connections.enumerated().map { index, connection in
            let repeated = counts[connection.email?.lowercased(), default: 0] > 1
            return connection.summary(number: index + 1, distinguish: repeated)
        }
        return InterviewReply(accounts: profiles, selected: selected, models: models,
                              question: question, issue: issue, firstPlanUse: firstPlanUse)
    }
}

/// A short-lived process owns the lock through refresh, replacement and the
/// request. A second process fails fast rather than reusing a rotated grant.
final class AccountFile {
    private let directory: Int32
    private static let name = "accounts.json"
    private static let maxBytes = 2 * 1_024 * 1_024

    init(folder: URL) throws {
        let path = folder.path
        guard mkdir(path, 0o700) == 0 || errno == EEXIST else { throw InterviewIssue.storage }
        let fd = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { throw InterviewIssue.storage }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else {
            close(fd)
            throw InterviewIssue.storage
        }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            throw InterviewIssue.busy
        }
        directory = fd
        // The renewable session belongs to this Mac. Exclude the directory
        // from backup, including files installed by future atomic replacements.
        var storage = folder
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? storage.setResourceValues(values)
    }

    deinit { close(directory) }

    func load() throws -> Accounts {
        let file = openat(directory, Self.name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard file >= 0 else {
            guard errno == ENOENT else { throw InterviewIssue.storage }
            return Accounts(host: UUID())
        }
        let input = FileHandle(fileDescriptor: file, closeOnDealloc: true)
        var info = stat()
        guard fstat(file, &info) == 0, info.st_uid == geteuid(),
              (info.st_mode & S_IFMT) == S_IFREG, info.st_mode & 0o077 == 0,
              info.st_nlink == 1, (1...Int64(Self.maxBytes)).contains(info.st_size),
              let data = try? input.read(upToCount: Int(info.st_size)), data.count == info.st_size,
              let accounts = try? JSONDecoder().decode(Accounts.self, from: data),
              accounts.connections.count <= 16 else { throw InterviewIssue.storage }
        return accounts
    }

    func save(_ accounts: Accounts) throws {
        let data = try JSONEncoder().encode(accounts)
        guard data.count <= Self.maxBytes else { throw InterviewIssue.storage }
        let name = UUID().uuidString + ".tmp"
        let file = openat(directory, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard file >= 0 else { throw InterviewIssue.storage }
        let out = FileHandle(fileDescriptor: file, closeOnDealloc: true)
        defer { unlinkat(directory, name, 0) }
        do {
            try out.write(contentsOf: data)
            try out.synchronize()
            try out.close()
        } catch { throw InterviewIssue.storage }
        guard renameat(directory, name, directory, Self.name) == 0 else { throw InterviewIssue.storage }
    }
}
