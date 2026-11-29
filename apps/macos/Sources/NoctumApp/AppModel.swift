import Foundation
import Observation

@MainActor @Observable
final class AppModel {
    var address = UserDefaults.standard.string(forKey: "daemonAddress") ?? "http://127.0.0.1:8420"
    var repositories: [Repository] = []
    var status: DaemonStatus?
    var report: CampaignReport?
    var repositoryID: Int64?
    var candidateID: Int64?
    var source: SourceSnapshot?
    var sourceCandidateID: Int64?
    var sourceError: String?
    var sourceLoading = false
    var connectionError: String?
    var actionError: String?
    var reportError: String?
    var lastUpdated: Date?
    var reportUpdated: Date?
    var notice: String?
    var loading = false
    var sending = false
    var files: [String] = []
    var heatCandidates: [Candidate] = []
    var filePath: String?
    var codeTarget: Candidate?
    var file: RepositoryFile?
    var fileError: String?
    var treeError: String?
    var filesLoading = false
    private var generation = 0
    private let daemon: DaemonLauncher
    private var allowAutomaticStart = true
    var daemonStopped = false
    var daemonOperation: String?
    var daemonError: String?

    init(daemon: DaemonLauncher = DaemonLauncher()) {
        self.daemon = daemon
    }

    var repository: Repository? { repositories.first { $0.id == repositoryID } }
    var candidate: Candidate? { report?.candidates.first { $0.id == candidateID } }
    var trials: [Trial] { report?.trials.filter { $0.candidateId == candidateID } ?? [] }
    var active: Bool { status?.campaignActive == true }
    var fileCandidates: [Candidate] {
        var candidates = heatCandidates.filter { $0.file == filePath }
        if let target = codeTarget, target.file == filePath,
           !candidates.contains(where: { $0.id == target.id }) { candidates.insert(target, at: 0) }
        return candidates
    }
    var stopping: Bool { active && (status?.activity?.stopRequested ?? stopRequested) }
    private var stopRequested = false

    func refresh() async {
        guard !loading, daemonOperation == nil else { return }
        loading = true
        defer { loading = false }
        await refreshData()
    }

    private func refreshData() async {
        let address = address
        let selectedID = repositoryID
        do {
            let api = try NoctumAPI(address: address)
            let newStatus: DaemonStatus
            if allowAutomaticStart {
                newStatus = try await daemon.connect { try await api.get("api/status") }
            } else {
                newStatus = try await api.get("api/status")
            }
            let newRepositories: [Repository] = try await api.get("api/repositories")
            guard self.address == address else { return }
            daemonStopped = false
            self.status = newStatus
            if !newStatus.campaignActive { stopRequested = false }
            self.repositories = newRepositories
            lastUpdated = Date()
            connectionError = nil
            if !newRepositories.contains(where: { $0.id == repositoryID }) {
                repositoryID = newRepositories.first?.id
            }
            if selectedID == repositoryID { await loadReport() }
        } catch {
            guard self.address == address, !Task.isCancelled else { return }
            daemonStopped = !allowAutomaticStart && (error as? URLError)?.code == .cannotConnectToHost
            connectionError = daemonStopped ? nil : "Cannot connect to Noctum. \(error.localizedDescription)"
            status = nil
            report = nil
            source = nil
            candidateID = nil
        }
    }

    func loadReport() async {
        generation += 1
        let requestGeneration = generation
        guard let id = repositoryID else { report = nil; return }
        let address = address
        do {
            let api = try NoctumAPI(address: address)
            let report: CampaignReport = try await api.get("api/repositories/\(id)/run")
            guard requestGeneration == generation, repositoryID == id, self.address == address else { return }
            let previousRun = self.report?.run?.id
            self.report = report
            reportError = nil
            reportUpdated = Date()
            if candidateID != nil && !report.candidates.contains(where: { $0.id == candidateID })
                && !heatCandidates.contains(where: { $0.id == candidateID }) && codeTarget?.id != candidateID {
                candidateID = nil
            }
            if previousRun != report.run?.id && candidateID == nil {
                candidateID = report.candidates.first?.id
            }
        } catch {
            guard requestGeneration == generation, repositoryID == id, self.address == address,
                  !Task.isCancelled else { return }
            reportError = error.localizedDescription
        }
    }

    func loadSource() async {
        source = nil
        sourceCandidateID = nil
        sourceError = nil
        sourceLoading = false
        guard let id = candidateID else { return }
        let address = address
        sourceLoading = true
        defer {
            if candidateID == id, self.address == address { sourceLoading = false }
        }
        do {
            let api = try NoctumAPI(address: address)
            let snapshot: SourceSnapshot = try await api.get("api/candidates/\(id)/source")
            guard candidateID == id, self.address == address else { return }
            source = snapshot
            sourceCandidateID = id
        } catch {
            guard candidateID == id, self.address == address, !Task.isCancelled else { return }
            sourceError = error.localizedDescription
        }
    }

    func loadFiles() async {
        guard let id = repositoryID else { return }
        let address = address
        filesLoading = true
        defer { filesLoading = false }
        do {
            let api = try NoctumAPI(address: address)
            async let fileList: [String] = api.get("api/repositories/\(id)/files")
            async let measurements: [Candidate] = api.get("api/repositories/\(id)/heat")
            let (paths, heat) = try await (fileList, measurements)
            guard repositoryID == id, self.address == address, !Task.isCancelled else { return }
            files = paths
            heatCandidates = heat
            treeError = nil
            if !paths.contains(filePath ?? "") && (codeTarget == nil || codeTarget?.file != filePath) {
                filePath = candidate.flatMap { paths.contains($0.file) ? $0.file : nil }
                    ?? paths.first { $0 == "src/lib.rs" }
                    ?? paths.first { $0.hasSuffix(".rs") }
                    ?? paths.first
            }
        } catch {
            guard repositoryID == id, self.address == address, !Task.isCancelled else { return }
            treeError = error.localizedDescription
        }
    }

    func loadFile() async {
        file = nil
        fileError = nil
        guard let id = repositoryID, let path = filePath else { return }
        let address = address
        let selected = fileCandidates.first { $0.id == candidateID }
        if selected?.file != path {
            candidateID = heatCandidates.first { $0.file == path }?.id
        }
        do {
            var query = URLComponents()
            query.queryItems = [URLQueryItem(name: "path", value: path)]
            let encodedQuery = (query.percentEncodedQuery ?? "").replacingOccurrences(of: "+", with: "%2B")
            let result: RepositoryFile = try await NoctumAPI(address: address)
                .get("api/repositories/\(id)/file?\(encodedQuery)")
            guard repositoryID == id, filePath == path, self.address == address, !Task.isCancelled else { return }
            file = result
        } catch {
            guard repositoryID == id, filePath == path, self.address == address, !Task.isCancelled else { return }
            fileError = error.localizedDescription
        }
    }

    func clearFiles() {
        files = []
        heatCandidates = []
        filePath = nil
        codeTarget = nil
        file = nil
        fileError = nil
        treeError = nil
    }

    func openInCode(_ candidate: Candidate) {
        codeTarget = candidate
        filePath = candidate.file
        candidateID = candidate.id
        file = nil
        fileError = nil
    }

    func run(_ request: CampaignRunRequest) async {
        guard !sending, daemonOperation == nil else { return }
        sending = true
        defer { sending = false }
        do {
            let api = try NoctumAPI(address: address)
            try await api.post("api/run", body: request)
            notice = "Campaign queued."
            actionError = nil
            await refresh()
        } catch { actionError = error.localizedDescription }
    }

    func stop() async {
        guard !sending, daemonOperation == nil else { return }
        sending = true
        defer { sending = false }
        do {
            try await NoctumAPI(address: address).post("api/stop")
            stopRequested = true
            notice = "Stop requested. Wait for cleanup."
            actionError = nil
            await refresh()
        } catch { actionError = error.localizedDescription }
    }

    enum DaemonCommand { case start, stop, restart }

    func controlDaemon(_ command: DaemonCommand) async {
        guard daemonOperation == nil, !loading, !sending else { return }
        daemonError = nil
        defer { daemonOperation = nil }
        do {
            let api = try NoctumAPI(address: address)
            if command != .start {
                daemonOperation = command == .restart ? "Restarting daemon" : "Stopping daemon"
                allowAutomaticStart = false
                try await api.post("api/daemon/stop")
                try await daemon.waitForStop { try await api.get("api/status") }
                daemonStopped = true
                status = nil
                report = nil
                repositoryID = nil
                repositories = []
                lastUpdated = nil
                connectionError = nil
                notice = nil
            }
            if command != .stop {
                daemonOperation = "Starting daemon"
                daemonStopped = false
                allowAutomaticStart = true
                daemon.retry()
                await refreshData()
            }
        } catch {
            daemonError = error.localizedDescription
        }
    }

    func connect() async {
        guard daemonOperation == nil, !loading else { return }
        daemonError = nil
        allowAutomaticStart = true
        daemonStopped = false
        daemon.retry()
        clearFiles()
        report = nil
        reportError = nil
        reportUpdated = nil
        lastUpdated = nil
        stopRequested = false
        source = nil
        candidateID = nil
        UserDefaults.standard.set(address, forKey: "daemonAddress")
        await refresh()
        await loadReport()
    }
}
