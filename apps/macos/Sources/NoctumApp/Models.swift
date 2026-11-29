import Foundation

struct Repository: Decodable, Identifiable, Sendable {
    let id: Int64
    let name: String
    let path: String
    let enabled: Bool
}

struct DaemonStatus: Decodable, Sendable {
    let campaignActive: Bool
    let phase: String
    let detail: String?
    let model: String
    let qemu: String
    var activity: DaemonActivity? = nil
}

struct DaemonActivity: Decodable, Sendable {
    let startedAt: String
    let elapsedSeconds: Double
    let stopRequested: Bool
    let repositoryPath: String?
}

struct Campaign: Decodable, Identifiable, Sendable {
    let id: Int64
    let gitSha: String
    let target: String
    let measurementProfile: String
    let startedAt: String
    let finishedAt: String?
    let status: String
    let error: String?
}

struct Baseline: Decodable, Identifiable, Sendable {
    let id: Int64
    let harness: String
    let testName: String
    let status: String
    let insnCount: Int64?
    let reason: String?
}

struct Candidate: Decodable, Identifiable, Sendable {
    let id: Int64
    let symbol: String
    let file: String
    let lineStart: Int
    let lineEnd: Int
    let exclusiveCount: Int64
    let share: Double
    let harness: String
    let testName: String
}

struct Trial: Decodable, Identifiable, Sendable {
    let id: Int64
    let candidateId: Int64
    let status: String
    let reason: String?
    let modelSummary: String?
    let unifiedDiff: String?
    let baselineCount: Int64?
    let insnCount: Int64?
    let improvementRatio: Double?
    let hostCheckPassed: Bool
    let stdoutMatched: Bool
    let toolOutput: String?
    let memoryBeforeJson: String?
    let memoryAfterJson: String?
    let analysisJson: String?
}

struct CampaignSummary: Decodable, Sendable {
    let acceptedChanges: Int
    let acceptedWorkloads: Int
    let modelTrials: Int
    let workloadAttempts: Int
}

struct CampaignOverview: Decodable, Sendable {
    let status: String
    let startedAt: String
    let baseCommit: String
    let summary: CampaignSummary
}

struct CampaignReport: Decodable, Sendable {
    let run: Campaign?
    let campaign: CampaignOverview?
    let baselines: [Baseline]
    let candidates: [Candidate]
    let trials: [Trial]
    let commits: [String: String]
    var commitOrder: [String]? = nil

    var completedTrials: Int {
        trials.filter { !["pending", "running", "incomplete"].contains($0.status) }.count
    }
}

struct SourceSnapshot: Decodable, Sendable {
    let fileBlob: String
    let source: String
}

struct RepositoryFile: Decodable, Sendable {
    let path: String
    let source: String
}

struct FileNode: Identifiable {
    let id: String
    let name: String
    let children: [FileNode]?

    static func tree(paths: [String], prefix: String = "") -> [FileNode] {
        let groups = Dictionary(grouping: paths) { String($0.split(separator: "/", maxSplits: 1)[0]) }
        return groups.map { name, paths in
            let id = prefix + name
            let tails = paths.compactMap { path -> String? in
                guard let slash = path.firstIndex(of: "/") else { return nil }
                return String(path[path.index(after: slash)...])
            }
            return FileNode(id: id, name: name, children: tails.isEmpty ? nil : tree(paths: tails, prefix: id + "/"))
        }.sorted {
            if ($0.children != nil) != ($1.children != nil) { return $0.children != nil }
            return $0.name.localizedStandardCompare($1.name) == .orderedAscending
        }
    }
}

struct FileHeat {
    private var counts: [String: Int] = [:]

    init(candidates: [Candidate]) {
        for candidate in candidates where candidate.exclusiveCount > 0 && candidate.share > 0 {
            let parts = candidate.file.split(separator: "/")
            guard !parts.isEmpty else { continue }
            for end in 1...parts.count {
                counts[parts.prefix(end).joined(separator: "/"), default: 0] += 1
            }
        }
    }

    func count(at path: String) -> Int { counts[path, default: 0] }
}

struct APIError: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

struct CampaignRunRequest: Encodable {
    var repositoryID: Int64?
    var durationSeconds: Int?
    var untilStopped: Bool?

    enum CodingKeys: String, CodingKey {
        case repositoryID = "repository_id"
        case durationSeconds = "duration_seconds"
        case untilStopped = "until_stopped"
    }
}

struct NoctumAPI: Sendable {
    let baseURL: URL

    init(address: String) throws {
        guard let url = URL(string: address), url.scheme == "http",
              let host = url.host, ["localhost", "127.0.0.1", "[::1]", "::1"].contains(host),
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              url.path.isEmpty || url.path == "/"
        else { throw APIError(message: "Use a local HTTP address, such as http://127.0.0.1:8420.") }
        baseURL = url
    }

    func get<T: Decodable & Sendable>(_ path: String) async throws -> T {
        let data = try await request(path)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(T.self, from: data)
    }

    func post(_ path: String, body: some Encodable = [String: Int]()) async throws {
        _ = try await request(path, body: JSONEncoder().encode(body))
    }

    private func request(_ path: String, body: Data? = nil) async throws -> Data {
        guard let url = URL(string: path, relativeTo: baseURL.appendingPathComponent("/")) else {
            throw APIError(message: "Invalid request path.")
        }
        var request = URLRequest(url: url)
        request.timeoutInterval = 15
        request.cachePolicy = .reloadIgnoringLocalCacheData
        if let body {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = body
        }
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let response = response as? HTTPURLResponse else {
            throw APIError(message: "No response from Noctum.")
        }
        guard (200..<300).contains(response.statusCode) else {
            let error = try? JSONDecoder().decode(ErrorBody.self, from: data)
            throw APIError(message: error?.error ?? "Request failed (HTTP \(response.statusCode)).")
        }
        return data
    }

    private struct ErrorBody: Decodable { let error: String }
}
