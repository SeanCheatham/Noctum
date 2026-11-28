import Foundation
import Testing
@testable import NoctumApp

@MainActor
struct DaemonLauncherTests {
    private let ready = DaemonStatus(campaignActive: false, phase: "idle", detail: nil, model: "present", qemu: "present")

    @Test func existingDaemonDoesNotNeedAnExecutable() async throws {
        let launcher = DaemonLauncher(directories: [])
        let status = try await launcher.connect { ready }
        #expect(status.phase == "idle")
        #expect(launcher.process == nil)
    }

    @Test func httpFailureDoesNotStartADaemon() async throws {
        let launcher = DaemonLauncher(directories: [])
        do {
            _ = try await launcher.connect { throw APIError(message: "Request failed (HTTP 500).") }
            Issue.record("Expected the HTTP error.")
        } catch {
            #expect(error.localizedDescription == "Request failed (HTTP 500).")
        }
        #expect(launcher.process == nil)
    }

    @Test func missingExecutableGivesInstallInstructions() async throws {
        let launcher = DaemonLauncher(directories: [])
        do {
            _ = try await launcher.connect { throw URLError(.cannotConnectToHost) }
            Issue.record("Expected a missing executable error.")
        } catch {
            #expect(error.localizedDescription.contains("install_local.sh"))
        }
    }

    @Test func refusedConnectionStartsOneProcessAndWaitsForReadiness() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let executable = directory.appendingPathComponent("noctum")
        try Data("#!/bin/sh\nprintf '%s' \"$1\"\nexec /bin/sleep 30\n".utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
        let launcher = DaemonLauncher(directories: [directory], logDirectory: directory)
        defer {
            if let process = launcher.process, process.isRunning {
                process.terminate()
                process.waitUntilExit()
            }
        }
        var requests = 0
        let status = try await launcher.connect {
            requests += 1
            if requests < 3 { throw URLError(.cannotConnectToHost) }
            return ready
        }
        #expect(status.phase == "idle")
        let process = try #require(launcher.process)
        #expect(process.isRunning)
        #expect(try String(contentsOf: directory.appendingPathComponent("daemon.log"), encoding: .utf8) == "start")
        launcher.retry()
        requests = 0
        _ = try await launcher.connect {
            requests += 1
            if requests == 1 { throw URLError(.cannotConnectToHost) }
            return ready
        }
        #expect(launcher.process === process)
    }
}
