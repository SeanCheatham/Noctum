import Foundation

@MainActor
final class DaemonLauncher {
    private(set) var process: Process?
    private var attempted = false
    private var startupError: Error?
    private let directories: [URL]
    private let logDirectory: URL

    init(directories: [URL]? = nil, logDirectory: URL? = nil) {
        let home = FileManager.default.homeDirectoryForCurrentUser
        let environment = ProcessInfo.processInfo.environment
        let build = Bundle.main.bundleURL.deletingLastPathComponent()
        let cargo = environment["CARGO_HOME"].map { URL(fileURLWithPath: $0) }
            ?? home.appendingPathComponent(".cargo")
        self.directories = directories ?? [
            build.appendingPathComponent("../aarch64-apple-darwin/\(build.lastPathComponent)").standardizedFileURL,
            build,
            cargo.appendingPathComponent("bin"),
            home.appendingPathComponent(".cargo/bin"),
            URL(fileURLWithPath: "/opt/homebrew/bin"),
            URL(fileURLWithPath: "/usr/local/bin")
        ] + (environment["PATH"] ?? "").split(separator: ":").map { URL(fileURLWithPath: String($0)) }
        self.logDirectory = logDirectory ?? home.appendingPathComponent("Library/Logs/Noctum")
    }

    func connect(status: () async throws -> DaemonStatus) async throws -> DaemonStatus {
        do { return try await status() }
        catch {
            guard (error as? URLError)?.code == .cannotConnectToHost else { throw error }
        }
        try Task.checkCancellation()
        if !attempted {
            attempted = true
            do { try start() }
            catch { startupError = error }
        }
        if let startupError { throw startupError }
        for _ in 0..<40 {
            try await Task.sleep(for: .milliseconds(250))
            do { return try await status() }
            catch {
                guard (error as? URLError)?.code == .cannotConnectToHost else { throw error }
            }
            if let process, !process.isRunning {
                throw APIError(message: "The daemon stopped (exit \(process.terminationStatus)). Read \(logDirectory.path)/daemon.log.")
            }
        }
        throw APIError(message: "The daemon did not connect. Check its web address and read \(logDirectory.path)/daemon.log.")
    }

    func waitForStop(status: () async throws -> DaemonStatus) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now + .seconds(60)
        repeat {
            do { _ = try await status() }
            catch let error as URLError {
                if error.code == .cannotConnectToHost { return }
                if error.code != .networkConnectionLost { throw error }
            }
            try await Task.sleep(for: .milliseconds(250))
        } while clock.now < deadline
        throw APIError(message: "The daemon did not stop within 60 seconds.")
    }

    func retry() {
        guard process?.isRunning != true else { return }
        attempted = false
        startupError = nil
        process = nil
    }

    private func start() throws {
        let files = FileManager.default
        guard let directory = directories.first(where: {
            files.isExecutableFile(atPath: $0.appendingPathComponent("noctum").path)
        }) else {
            throw APIError(message: "Cannot find noctum. Run install_local.sh, then try again.")
        }
        try files.createDirectory(at: logDirectory, withIntermediateDirectories: true)
        let log = logDirectory.appendingPathComponent("daemon.log")
        if !files.fileExists(atPath: log.path) { files.createFile(atPath: log.path, contents: nil) }
        let output = try FileHandle(forWritingTo: log)
        defer { try? output.close() }
        try output.seekToEnd()
        let child = Process()
        child.executableURL = directory.appendingPathComponent("noctum")
        child.arguments = ["start"]
        child.currentDirectoryURL = files.homeDirectoryForCurrentUser
        child.standardInput = FileHandle.nullDevice
        child.standardOutput = output
        child.standardError = output
        var environment = ProcessInfo.processInfo.environment
        let homeBin = files.homeDirectoryForCurrentUser.appendingPathComponent(".cargo/bin").path
        environment["PATH"] = "\(directory.path):\(homeBin):\(environment["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin")"
        let helper = directory.appendingPathComponent("noctum-host")
        let buildHelper = directory.appendingPathComponent("../../\(directory.lastPathComponent)/noctum-host").standardizedFileURL
        if !files.isExecutableFile(atPath: helper.path), files.isExecutableFile(atPath: buildHelper.path) {
            environment["NOCTUM_HOST_HELPER"] = buildHelper.path
        }
        child.environment = environment
        try child.run()
        process = child
    }
}
