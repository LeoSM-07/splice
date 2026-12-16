// App-side wrapper over the Rust core. Every FFI call and JSON decode runs on a background
// queue; the main actor only ever sees decoded models.

import Foundation
import SpliceCore

extension Notification.Name {
    static let spliceSessionChanged = Notification.Name("app.splice.sessionChanged")
}

/// Runs blocking core work off the main thread.
enum CoreRunner {
    static let queue = DispatchQueue(label: "app.splice.core", qos: .userInitiated, attributes: .concurrent)

    static func run<T>(_ work: @escaping () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<T, Error>) in
            queue.async {
                do {
                    continuation.resume(returning: try work())
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    /// Non-throwing work (e.g. functions that return JSON strings without `throws`).
    static func run<T>(_ work: @escaping () -> T) async -> T {
        await withCheckedContinuation { (continuation: CheckedContinuation<T, Never>) in
            queue.async {
                continuation.resume(returning: work())
            }
        }
    }
}

/// Typed, async wrappers around the core's JSON browse/search functions. Decoding happens on
/// the background queue together with the FFI call.
enum SpliceAPI {
    static func home(sessionJSON: String) async throws -> [HomeRow] {
        try await CoreRunner.run {
            let json = try SpliceCore.home(sessionJson: sessionJSON)
            return try CoreJSON.decode(HomeResponse.self, from: json).rows
        }
    }

    static func libraries(sessionJSON: String) async throws -> [Library] {
        try await CoreRunner.run {
            let json = try SpliceCore.libraries(sessionJson: sessionJSON)
            return try CoreJSON.decode([Library].self, from: json)
        }
    }

    static func info(sessionJSON: String, itemID: String) async throws -> Info {
        try await CoreRunner.run {
            let json = try SpliceCore.itemInfo(sessionJson: sessionJSON, itemId: itemID)
            return try CoreJSON.decode(Info.self, from: json)
        }
    }

    static func seasons(sessionJSON: String, seriesID: String) async throws -> [Season] {
        try await CoreRunner.run {
            let json = try SpliceCore.seasons(sessionJson: sessionJSON, seriesId: seriesID)
            return try CoreJSON.decode([Season].self, from: json)
        }
    }

    static func episodes(sessionJSON: String, seriesID: String, seasonID: String) async throws -> [Episode] {
        try await CoreRunner.run {
            let json = try SpliceCore.episodes(sessionJson: sessionJSON, seriesId: seriesID, seasonId: seasonID)
            return try CoreJSON.decode([Episode].self, from: json)
        }
    }

    static func search(sessionJSON: String, term: String) async throws -> [Item] {
        try await CoreRunner.run {
            let json = try SpliceCore.searchMedia(sessionJson: sessionJSON, term: term)
            return try CoreJSON.decode([Item].self, from: json)
        }
    }

    static func libraryPage(
        sessionJSON: String,
        libraryJSON: String,
        sortKey: String,
        sortDir: String,
        start: Int,
        limit: Int
    ) async throws -> (items: [Item], total: Int) {
        try await CoreRunner.run {
            let query = LibraryQueryRequest(
                genres: [], decades: [], contentRatings: [], minScore: nil, lengths: [],
                watched: nil, favorites: false, qualities: [], studios: [], statuses: [],
                sortKey: sortKey, sortDir: sortDir
            )
            let page = try SpliceCore.libraryQuery(
                sessionJson: sessionJSON,
                libraryJson: libraryJSON,
                query: query,
                start: UInt64(start),
                limit: UInt64(limit)
            )
            let items = try CoreJSON.decode([Item].self, from: page.itemsJson)
            return (items, Int(page.total))
        }
    }

    static func setFavorite(sessionJSON: String, itemID: String, favorite: Bool) async throws {
        try await CoreRunner.run {
            try SpliceCore.setFavorite(sessionJson: sessionJSON, itemId: itemID, favorite: favorite)
        }
    }

    static func playbackOptions() async -> PlaybackOptionsRecord {
        await CoreRunner.run { SpliceCore.defaultPlaybackOptions() }
    }
}

/// Session, profiles and cached library lists. Main-actor state; all core calls go through
/// `CoreRunner`.
@MainActor
final class AppState {
    static let shared = AppState()

    private(set) var core: Core?
    private(set) var session: Session?
    private(set) var sessionJSON: String?
    private(set) var profiles: ProfilesFile?

    private var librariesCache: [Library]?
    private var librariesTask: Task<[Library], Error>?

    var server: String { session?.server ?? "" }
    var isSignedIn: Bool { session != nil && sessionJSON != nil }
    var currentProfile: ProfileChoice? { profiles?.currentProfile }

    private var storageRoot: String {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent("Splice", isDirectory: true).path
    }

    // MARK: Lifecycle

    /// Creates the core, migrates nothing (fresh storage root), loads saved profiles and the
    /// active session. A UI-test hook may sign in automatically from launch environment:
    /// `SPLICE_E2E_AUTO_SIGNIN=1`, `SPLICE_E2E_SERVER`, `SPLICE_E2E_USER`, `SPLICE_E2E_PASS`.
    func bootstrap() async {
        if core == nil {
            let root = storageRoot
            core = await CoreRunner.run { Core(storageRoot: root, appName: "Splice (iOS)") }
            // Fire-and-forget cache trim on launch.
            CoreRunner.queue.async { trimImageCache() }
        }
        guard let core else { return }
        await reloadProfiles()

        let env = ProcessInfo.processInfo.environment
        if let labs = env["SPLICE_E2E_LABS"] {
            for id in labs.split(separator: ",") {
                _ = try? await CoreRunner.run { try core.labsSet(id: String(id), on: true) }
            }
        }
        if env["SPLICE_E2E_AUTO_SIGNIN"] == "1", session == nil, let server = env["SPLICE_E2E_SERVER"], !server.isEmpty {
            let user = env["SPLICE_E2E_USER"] ?? "demo"
            let pass = env["SPLICE_E2E_PASS"] ?? "demo"
            try? await signIn(serverUrl: server, username: user, password: pass)
            return
        }

        if let json = await CoreRunner.run({ core.activeSessionJson() }) {
            if let decoded = try? CoreJSON.decode(Session.self, from: json) {
                session = decoded
                sessionJSON = json
            }
        }
    }

    func reloadProfiles() async {
        guard let core else { return }
        let json = await CoreRunner.run { core.profilesJson() }
        profiles = try? CoreJSON.decode(ProfilesFile.self, from: json)
    }

    // MARK: Auth

    func signIn(serverUrl: String, username: String, password: String) async throws {
        guard let core else { throw CoreError.Message(message: "The app isn't ready yet.") }
        let json = try await CoreRunner.run {
            try core.signIn(serverUrl: serverUrl, username: username, password: password)
        }
        let decoded = try CoreJSON.decode(Session.self, from: json)
        let profilesJson = await CoreRunner.run { core.profilesJson() }
        session = decoded
        sessionJSON = json
        profiles = try? CoreJSON.decode(ProfilesFile.self, from: profilesJson)
        librariesCache = nil
        librariesTask = nil
        NotificationCenter.default.post(name: .spliceSessionChanged, object: nil)
    }

    func activate(serverUrl: String, userId: String) async throws {
        guard let core else { throw CoreError.Message(message: "The app isn't ready yet.") }
        let json = try await CoreRunner.run {
            try core.activate(serverUrl: serverUrl, userId: userId)
        }
        let decoded = try CoreJSON.decode(Session.self, from: json)
        let profilesJson = await CoreRunner.run { core.profilesJson() }
        session = decoded
        sessionJSON = json
        profiles = try? CoreJSON.decode(ProfilesFile.self, from: profilesJson)
        librariesCache = nil
        librariesTask = nil
        NotificationCenter.default.post(name: .spliceSessionChanged, object: nil)
    }

    func signOutCurrent() async {
        guard let core, let current = session, let server = profiles?.servers.first(where: { $0.url == current.server }) else {
            session = nil
            sessionJSON = nil
            NotificationCenter.default.post(name: .spliceSessionChanged, object: nil)
            return
        }
        let serverUrl = server.url
        let userId = current.userId
        _ = await CoreRunner.run { core.signOut(serverUrl: serverUrl, userId: userId) }
        let profilesJson = await CoreRunner.run { core.profilesJson() }
        profiles = try? CoreJSON.decode(ProfilesFile.self, from: profilesJson)
        if let json = await CoreRunner.run({ core.activeSessionJson() }),
           let decoded = try? CoreJSON.decode(Session.self, from: json) {
            session = decoded
            sessionJSON = json
        } else {
            session = nil
            sessionJSON = nil
        }
        librariesCache = nil
        librariesTask = nil
        NotificationCenter.default.post(name: .spliceSessionChanged, object: nil)
    }

    // MARK: Libraries

    func libraries() async throws -> [Library] {
        if let librariesCache { return librariesCache }
        if let task = librariesTask { return try await task.value }
        guard let sessionJSON else { throw CoreError.Message(message: "Not signed in.") }
        let task = Task<[Library], Error> {
            try await SpliceAPI.libraries(sessionJSON: sessionJSON)
        }
        librariesTask = task
        do {
            let libs = try await task.value
            librariesCache = libs
            librariesTask = nil
            return libs
        } catch {
            librariesTask = nil
            throw error
        }
    }

    func library(kind: String) async throws -> Library? {
        let libs = try await libraries()
        if let exact = libs.first(where: { $0.kind == kind }) { return exact }
        return nil
    }
}
