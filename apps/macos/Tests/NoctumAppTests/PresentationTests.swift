import AppKit
import Foundation
import SwiftUI
import Testing
@testable import NoctumApp

@MainActor
struct PresentationTests {
    private var baselines: [Baseline] {
        [Baseline(id: 1, harness: "parser", testName: "large_input", status: "measured", insnCount: 1000, reason: nil),
         Baseline(id: 2, harness: "memory", testName: "small_input", status: "skipped_small", insnCount: 120, reason: "The workload is below the instruction floor."),
         Baseline(id: 3, harness: "parser", testName: "parallel_input", status: "skipped_nondet", insnCount: nil, reason: "Counts differed. Check thread scheduling."),
         Baseline(id: 4, harness: "network", testName: "remote_input", status: "skipped_env", insnCount: nil, reason: "denylist: TcpStream")]
    }

    private var candidates: [Candidate] {
        [
            Candidate(id: 1, symbol: "parse", file: "src/parser.rs", lineStart: 10, lineEnd: 24, exclusiveCount: 700, share: 0.7, harness: "parser", testName: "large_input"),
            Candidate(id: 2, symbol: "allocate", file: "src/memory.rs", lineStart: 1, lineEnd: 8, exclusiveCount: 200, share: 0.2, harness: "memory", testName: "small_input"),
            Candidate(id: 3, symbol: "read", file: "src/parser.rs", lineStart: 30, lineEnd: 40, exclusiveCount: 200, share: 0.2, harness: "parser", testName: "large_input")
        ]
    }

    private func trial(_ id: Int64, candidate: Int64, status: String) -> Trial {
        Trial(id: id, candidateId: candidate, status: status, reason: nil,
              modelSummary: "Remove a repeated allocation.", unifiedDiff: "@@ -1 +1 @@\n-    input.to_vec()\n+    input\n",
              baselineCount: 1000, insnCount: 800, improvementRatio: 0.2,
              hostCheckPassed: true, stdoutMatched: true, toolOutput: "Other stable workloads checked: 2 of 2.",
              memoryBeforeJson: #"{"allocations":10,"allocated_bytes":1000}"#,
              memoryAfterJson: #"{"allocations":5,"allocated_bytes":500}"#, analysisJson: nil)
    }

    private var trials: [Trial] {
        [trial(10, candidate: 1, status: "accepted"), trial(12, candidate: 1, status: "rejected"),
         trial(11, candidate: 2, status: "rejected")]
    }

    @Test func searchCombinesTermsAcrossFunctionPathAndWorkload() {
        let query = CandidateQuery(search: "PARSER large_input parse", workload: "parser :: large_input")
        #expect(query.apply(to: candidates, trials: trials).map(\.id) == [1, 3])
        #expect(CandidateQuery(search: "missing").apply(to: candidates, trials: trials).isEmpty)
        #expect(CandidateQuery(search: " \n ").apply(to: candidates, trials: trials).count == 3)
    }

    @Test func acceptedResultsRemainVisibleAfterALaterRejection() {
        #expect(CandidateQuery(result: .accepted).apply(to: candidates, trials: trials).map(\.id) == [1])
        #expect(CandidateQuery(result: .other).apply(to: candidates, trials: trials).map(\.id) == [2])
        #expect(CandidateQuery(result: .untried).apply(to: candidates, trials: trials).map(\.id) == [3])
        #expect(CandidateQuery.outcome(for: 1, trials: trials) == "accepted")
        #expect(CandidateQuery.outcome(for: 3, trials: trials) == "not_tried")
        #expect(CandidateQuery.outcome(for: 2, trials: [trial(20, candidate: 2, status: "error")] + trials) == "error")
    }

    @Test func sortUsesStableTies() {
        #expect(CandidateQuery().apply(to: candidates.reversed(), trials: trials).map(\.id) == [1, 2, 3])
        #expect(CandidateQuery(order: .name).apply(to: candidates, trials: trials).map(\.id) == [2, 1, 3])
        #expect(CandidateQuery(order: .trials).apply(to: candidates, trials: trials).map(\.id) == [1, 2, 3])
    }

    @Test func datesAcceptDaemonAndDatabaseFormatsAndKeepUnknownValues() {
        #expect(DisplayDate.date("2026-11-28T16:00:00Z") != nil)
        #expect(DisplayDate.date("2026-11-28T16:00:00.123+00:00") != nil)
        #expect(DisplayDate.date("2026-11-28 16:00:00") == DisplayDate.date("2026-11-28T16:00:00Z"))
        #expect(DisplayDate.text("unknown") == "unknown")
    }

    @Test func baselineFiltersUseResultsRatherThanThePresenceOfCounts() {
        #expect(BaselineQuery(result: .measured).apply(to: baselines).map(\.id) == [1])
        #expect(BaselineQuery(result: .attention).apply(to: baselines).map(\.id) == [2, 3, 4])
        #expect(BaselineQuery(search: "PARSER thread", result: .attention).apply(to: baselines).map(\.id) == [3])
        #expect(BaselineQuery(search: "missing").apply(to: baselines).isEmpty)
        #expect(BaselineQuery(search: " \n ").apply(to: baselines).map(\.id) == [1, 2, 3, 4])
    }

    @Test func baselineGuidanceKeepsUnknownResultsAvailableForReview() {
        #expect(BaselineGuidance(baselines[0]) == nil)
        #expect(BaselineGuidance(baselines[1])?.title == "Below the instruction floor")
        #expect(BaselineGuidance(baselines[2])?.title == "Counts are not repeatable")
        let unknown = Baseline(id: 5, harness: "h", testName: "t", status: "new_status", insnCount: nil, reason: nil)
        #expect(BaselineQuery(result: .attention).apply(to: [unknown]).count == 1)
        #expect(BaselineGuidance(unknown)?.title == "Result needs review")
    }

    @Test func failedSourceRequestsClearTheirLoadingState() async {
        let model = AppModel()
        model.address = "invalid"
        model.candidateID = 1
        await model.loadSource()
        #expect(!model.sourceLoading)
        #expect(model.sourceError != nil)
        model.candidateID = nil
        await model.loadSource()
        #expect(!model.sourceLoading)
        #expect(model.sourceError == nil)
    }

    @Test func resourceChangesKeepIncreasesAndZeroBaselinesExplicit() {
        #expect(ResourceComparison(name: "x", before: 1000, after: 800).direction == -1)
        #expect(ResourceComparison(name: "x", before: 1000, after: 1100).direction == 1)
        #expect(ResourceComparison(name: "x", before: 0, after: 1).change == "1 more · zero baseline")
        #expect(ResourceComparison(name: "x", before: 0, after: 0).change == "No change")
        #expect(ResourceComparison(name: "x", before: nil, after: 0).change == "Not measured")
        #expect(ResourceComparison(name: "x", before: UInt64.max, after: 0).direction == -1)
    }

    @Test func invalidMemoryRecordsDoNotBecomeZeroMeasurements() {
        let invalid = Trial(id: 20, candidateId: 1, status: "rejected", reason: nil,
                            modelSummary: nil, unifiedDiff: nil, baselineCount: -1, insnCount: 0,
                            improvementRatio: nil, hostCheckPassed: false, stdoutMatched: false,
                            toolOutput: nil, memoryBeforeJson: "{}",
                            memoryAfterJson: #"{"allocations":0,"allocated_bytes":0}"#, analysisJson: nil)
        let rows = ResourceComparison.rows(for: invalid)
        #expect(rows.count == 3)
        #expect(rows[0].before == nil)
        #expect(rows[1].before == nil)
        #expect(rows[1].after == 0)
        #expect(rows[1].change == "Not measured")
    }

    @Test func progressDecodesNewAndOldStatusData() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let old = Data(#"{"campaign_active":true,"phase":"measuring","detail":"h :: work","model":"present","qemu":"present"}"#.utf8)
        #expect(try decoder.decode(DaemonStatus.self, from: old).activity == nil)
        let current = Data(#"{"campaign_active":true,"phase":"checking","detail":"h :: work","model":"present","qemu":"present","activity":{"started_at":"2026-11-28T16:00:00Z","elapsed_seconds":65,"stop_requested":true,"repository_path":"/repo"}}"#.utf8)
        let status = try decoder.decode(DaemonStatus.self, from: current)
        #expect(status.activity?.elapsedSeconds == 65)
        #expect(status.activity?.stopRequested == true)
        #expect(status.activity?.repositoryPath == "/repo")
        let model = AppModel()
        model.status = status
        #expect(model.stopping)
        model.status = DaemonStatus(campaignActive: false, phase: "idle", detail: nil, model: "present", qemu: "present")
        #expect(!model.stopping)
        #expect(ProgressDisplay.elapsed(3665) == "01:01:05")
        #expect(ProgressDisplay.elapsed(-10) == "00:00:00")
        #expect(ProgressDisplay.phase("measuring", stopping: true) == "Stopping and cleanup")
    }

    @Test func completedTrialCountsExcludePendingAndIncompleteResults() {
        let report = CampaignReport(run: nil, campaign: nil, baselines: [], candidates: candidates,
                                    trials: trials + [trial(13, candidate: 1, status: "incomplete"),
                                                      trial(14, candidate: 2, status: "pending")],
                                    commits: ["10": "change"], commitOrder: ["workload", "change"])
        #expect(report.completedTrials == 3)
        #expect(report.commitOrder == ["workload", "change"])
    }

    @Test func codeNavigationKeepsTheReviewedMeasurement() async {
        let model = AppModel()
        model.repositoryID = 1
        model.address = "invalid"
        model.heatCandidates = [candidates[2]]
        model.openInCode(candidates[0])
        #expect(model.filePath == "src/parser.rs")
        #expect(model.fileCandidates.map(\.id) == [1, 3])
        await model.loadFile()
        #expect(model.candidateID == 1)
        #expect(model.codeTarget?.id == 1)
        model.clearFiles()
        #expect(model.codeTarget == nil)
        #expect(model.fileCandidates.isEmpty)
    }

    @Test func renderWorkspaces() async throws {
        guard let directory = ProcessInfo.processInfo.environment["NOCTUM_GUI_RENDER_DIR"] else { return }
        let model = AppModel()
        model.status = DaemonStatus(campaignActive: false, phase: "idle", detail: "Ready for a campaign", model: "Local model", qemu: "Ready")
        model.reportUpdated = Date()
        model.report = CampaignReport(
            run: Campaign(id: 42, gitSha: "a1b2c3d4", target: "aarch64-unknown-linux-musl", measurementProfile: "ram-insn-v2",
                          startedAt: "2026-11-28T16:00:00Z", finishedAt: "2026-11-28T16:30:00Z", status: "ok", error: nil),
            campaign: CampaignOverview(status: "time_limit", startedAt: "2026-11-28T16:00:00Z", baseCommit: "a1b2c3d4",
                                       summary: CampaignSummary(acceptedChanges: 1, acceptedWorkloads: 1, modelTrials: 3, workloadAttempts: 2)),
            baselines: baselines,
            candidates: candidates, trials: trials, commits: ["10": "f1e2d3c4b5a6"],
            commitOrder: ["aabbccddeeff", "f1e2d3c4b5a6"])
        model.candidateID = 1
        model.openInCode(candidates[0])
        model.files = ["src/parser.rs", "src/memory.rs"]
        model.heatCandidates = candidates
        model.sourceCandidateID = 1
        model.source = SourceSnapshot(fileBlob: "aabbccddeeff", source: String(repeating: "\n", count: 9) + "fn parse(input: &[u8]) {\n    consume(input);\n}\n")
        model.lastUpdated = Date()
        model.status = DaemonStatus(campaignActive: true, phase: "measuring", detail: "parser :: large_input", model: "Local model", qemu: "Ready",
                                    activity: DaemonActivity(startedAt: "2026-11-28T16:00:00Z", elapsedSeconds: 3665, stopRequested: false, repositoryPath: "/repo"))
        for (name, view) in [("campaign", AnyView(CampaignView(model: model))),
                             ("review", AnyView(CandidateWorkspace(model: model))),
                             ("order", AnyView(CommitOrderPanel(report: model.report!, expanded: true).padding(24))),
                             ("baselines", AnyView(BaselinePanel(baselines: baselines).padding(24))),
                             ("code", AnyView(CodeWorkspace(model: model))),
                             ("stopping", AnyView(ActivityPanel(model: model).padding(24)))] {
            if name == "stopping" {
                model.status = DaemonStatus(campaignActive: true, phase: "measuring", detail: "parser :: large_input", model: "Local model", qemu: "Ready",
                                            activity: DaemonActivity(startedAt: "2026-11-28T16:00:00Z", elapsedSeconds: 3665, stopRequested: true, repositoryPath: "/repo"))
            }
            for width in [800, 1060] {
                for scheme in [ColorScheme.light, .dark] {
                    let host = NSHostingView(rootView: view.environment(\.colorScheme, scheme).frame(width: CGFloat(width), height: 760))
                    host.frame = NSRect(x: 0, y: 0, width: width, height: 760)
                    let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
                    window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
                    window.backgroundColor = .windowBackgroundColor
                    window.contentView = host
                    window.center()
                    window.orderFrontRegardless()
                    host.layoutSubtreeIfNeeded()
                    window.display()
                    try await Task.sleep(for: .milliseconds(150))
                    let capture = Process()
                    capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
                    capture.arguments = ["-x", "-l", String(window.windowNumber),
                                         URL(fileURLWithPath: directory).appendingPathComponent("\(name)-\(width)-\(scheme).png").path]
                    try capture.run()
                    capture.waitUntilExit()
                    #expect(capture.terminationStatus == 0)
                    window.orderOut(nil)
                }
            }
        }
    }
}
