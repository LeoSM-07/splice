// Codable mirrors of the JSON payloads returned by the Rust core (`crates/splice-core`).
// Field names are camelCase; `JSONDecoder.splice` converts the core's snake_case keys.

import Foundation
import SpliceCore

/// A Jellyfin image reference: the item id whose image to show and its tag.
/// The core serialises `Option<(String, String)>` as `["id", "tag"]` (or null).
struct ImageRef: Equatable, Hashable, Sendable {
    let id: String
    let tag: String

    init(id: String, tag: String) {
        self.id = id
        self.tag = tag
    }
}

extension ImageRef: Decodable {
    init(from decoder: Decoder) throws {
        var c = try decoder.unkeyedContainer()
        id = try c.decode(String.self)
        tag = try c.decode(String.self)
    }
}

/// A poster (or still) to load plus its BlurHash placeholder.
struct ImageSpec: Equatable, Hashable, Sendable {
    let url: String
    let hash: String?
}

struct Session: Decodable, Equatable, Sendable {
    let server: String
    let serverName: String
    let deviceId: String
    let token: String?
    let userId: String
    let userName: String
    let autoPlay: Bool?

    var autoPlays: Bool { autoPlay ?? true }
}

struct Item: Decodable, Hashable, Sendable {
    let id: String
    let kind: String
    let seriesId: String?
    let seasonId: String?
    let title: String
    let sub: String
    let image: ImageRef?
    let backdrop: ImageRef?
    let logo: ImageRef?
    let year: String
    let played: Bool
    let favorite: Bool
    let position: Double
    let progress: Double?
    let canDelete: Bool
    let seasonName: String?
    let imageHash: String?
    let backdropHash: String?
    let original: String

    var isEpisode: Bool { kind == "Episode" }
    var isSeries: Bool { kind == "Series" }
    var isMovie: Bool { kind == "Movie" }

    static func == (lhs: Item, rhs: Item) -> Bool { lhs.id == rhs.id }
    func hash(into hasher: inout Hasher) { hasher.combine(id) }
}

struct HomeRow: Decodable, Sendable {
    let title: String
    let items: [Item]
}

struct HomeResponse: Decodable, Sendable {
    let rows: [HomeRow]
}

struct Person: Decodable, Sendable {
    let id: String
    let name: String
    let role: String?
    let kind: String
    let image: ImageRef?

    var roleLine: String {
        let r = (role ?? "").trimmingCharacters(in: .whitespaces)
        if r.isEmpty { return kind }
        return kind == "Actor" ? r : r
    }
}

struct Info: Decodable, Sendable {
    let id: String
    let kind: String
    let title: String
    let year: String
    let rating: String?
    let score: Double?
    let runtime: String?
    let genres: [String]
    let overview: String
    let poster: ImageRef?
    let backdrop: ImageRef?
    let logo: ImageRef?
    let resume: Double
    let played: Bool
    let favorite: Bool
    let canDelete: Bool
    let posterHash: String?
    let backdropHash: String?
    let people: [Person]

    var isSeries: Bool { kind == "Series" }
}

struct Season: Decodable, Hashable, Sendable {
    let id: String
    let name: String

    static func == (lhs: Season, rhs: Season) -> Bool { lhs.id == rhs.id }
    func hash(into hasher: inout Hasher) { hasher.combine(id) }
}

struct Episode: Decodable, Hashable, Sendable {
    let id: String
    let number: Int?
    let title: String
    let runtime: String?
    let overview: String
    let still: ImageRef?
    let played: Bool
    let progress: Double?
    let resume: Double
    let season: Int?
    let favorite: Bool
    let canDelete: Bool
    let stillHash: String?

    static func == (lhs: Episode, rhs: Episode) -> Bool { lhs.id == rhs.id }
    func hash(into hasher: inout Hasher) { hasher.combine(id) }

    /// "S1 E2" style short label from the episode's season/number.
    var codeLabel: String? {
        switch (season, number) {
        case let (s?, n?): return "S\(s) E\(n)"
        case let (nil, n?): return "E\(n)"
        case let (s?, nil): return "S\(s)"
        default: return nil
        }
    }
}

struct Library: Codable, Hashable, Sendable {
    let id: String
    let name: String
    let kind: String
}

// MARK: - Saved profiles (profiles.json)

struct SavedProfile: Decodable, Hashable, Sendable {
    let userId: String
    let name: String
    let imageTag: String?
    let token: String
    let deviceId: String
}

struct SavedServer: Decodable, Hashable, Sendable {
    let url: String
    let name: String
    let active: String?
    let list: [SavedProfile]
}

struct ProfilesFile: Decodable, Sendable {
    let servers: [SavedServer]
    let current: String?
}

/// A profile together with the server it belongs to, for the account menu.
struct ProfileChoice: Hashable, Sendable {
    let profile: SavedProfile
    let server: SavedServer
    var displayName: String { profile.name }
    var serverName: String { server.name }
}

extension ProfilesFile {
    var currentProfile: ProfileChoice? {
        let server = servers.first(where: { $0.url == current && $0.active != nil })
            ?? servers.first(where: { $0.active != nil })
        guard let server else { return nil }
        guard let userId = server.active, let profile = server.list.first(where: { $0.userId == userId }) else {
            return server.list.first.map { ProfileChoice(profile: $0, server: server) }
        }
        return ProfileChoice(profile: profile, server: server)
    }

    var allProfiles: [ProfileChoice] {
        servers.flatMap { server in server.list.map { ProfileChoice(profile: $0, server: server) } }
    }
}

// MARK: - Decoding helpers

extension JSONDecoder {
    /// Decoder matching the Rust core's serde output (snake_case keys, no date decoding).
    static var splice: JSONDecoder {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }
}

enum CoreJSON {
    static func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        try JSONDecoder.splice.decode(type, from: data)
    }

    static func decode<T: Decodable>(_ type: T.Type, from string: String) throws -> T {
        guard let data = string.data(using: .utf8) else {
            throw CoreError.Message(message: "Invalid UTF-8 payload")
        }
        return try decode(type, from: data)
    }
}

extension CoreError {
    /// The human-readable message carried by any core error.
    var userMessage: String {
        switch self {
        case .Message(let message): return message
        }
    }
}

// MARK: - Image URL construction (mirrors core `api::image_url`)

enum MediaImage {
    static func url(server: String, kind: String, ref: ImageRef, width: Int, height: Int = 0, quality: Int) -> String {
        let size = height > 0 ? "fillWidth=\(width)&fillHeight=\(height)" : "fillWidth=\(width)"
        return "\(server)/Items/\(ref.id)/Images/\(kind)?\(size)&quality=\(quality)&tag=\(ref.tag)"
    }

    static func poster(server: String, item: Item) -> ImageSpec? {
        guard let ref = item.image else { return nil }
        return ImageSpec(url: url(server: server, kind: "Primary", ref: ref, width: 400, quality: 80), hash: item.imageHash)
    }

    static func poster(server: String, info: Info) -> ImageSpec? {
        guard let ref = info.poster else { return nil }
        return ImageSpec(url: url(server: server, kind: "Primary", ref: ref, width: 400, quality: 80), hash: info.posterHash)
    }

    static func backdrop(server: String, info: Info) -> ImageSpec? {
        guard let ref = info.backdrop else { return nil }
        return ImageSpec(url: url(server: server, kind: "Backdrop", ref: ref, width: 960, quality: 80), hash: info.backdropHash)
    }

    static func still(server: String, episode: Episode) -> ImageSpec? {
        guard let ref = episode.still else { return nil }
        return ImageSpec(url: url(server: server, kind: "Primary", ref: ref, width: 480, height: 270, quality: 80), hash: episode.stillHash)
    }

    static func avatar(server: String, person: Person) -> ImageSpec? {
        guard let ref = person.image else { return nil }
        return ImageSpec(url: url(server: server, kind: "Primary", ref: ref, width: 120, height: 120, quality: 70), hash: nil)
    }
}
