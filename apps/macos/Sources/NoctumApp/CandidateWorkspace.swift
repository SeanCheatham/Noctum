import AppKit
import SwiftUI

struct CandidateWorkspace: View {
    @Bindable var model: AppModel
    @State private var workload = ""

    private var workloads: [String] {
        Array(Set(model.report?.candidates.map { "\($0.harness) :: \($0.testName)" } ?? [])).sorted()
    }

    private var candidates: [Candidate] {
        (model.report?.candidates ?? []).filter {
            workload.isEmpty || "\($0.harness) :: \($0.testName)" == workload
        }
    }

    var body: some View {
        if model.report?.candidates.isEmpty != false {
            ContentUnavailableView("No candidates", systemImage: "curlybraces",
                                   description: Text("Run a campaign with an eligible workload. Candidates appear after baseline measurement."))
        } else {
            HSplitView {
                VStack(alignment: .leading, spacing: 0) {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Candidates").font(.headline)
                        Picker("Workload", selection: $workload) {
                            Text("All workloads").tag("")
                            ForEach(workloads, id: \.self) { Text($0).tag($0) }
                        }.labelsHidden()
                    }.padding(16)
                    List(selection: $model.candidateID) {
                        ForEach(candidates) { candidate in
                            VStack(alignment: .leading, spacing: 7) {
                                Text(candidate.symbol).font(.system(.body, design: .monospaced).weight(.medium))
                                Text(candidate.file).font(.caption).foregroundStyle(.secondary)
                                HStack {
                                    Text(candidate.share, format: .percent.precision(.fractionLength(1)))
                                    Spacer()
                                    Text(outcome(candidate.id)).foregroundStyle(.secondary)
                                }.font(.caption)
                                GeometryReader { geometry in
                                    RoundedRectangle(cornerRadius: 2).fill(.orange.opacity(0.6))
                                        .frame(width: geometry.size.width * min(max(candidate.share, 0), 1))
                                }.frame(height: 3)
                            }.padding(.vertical, 6).tag(candidate.id)
                        }
                    }
                }.frame(minWidth: 240, idealWidth: 290, maxWidth: 400)
                if let candidate = model.candidate {
                    VStack(alignment: .leading, spacing: 0) {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(candidate.symbol).font(.title2.bold()).textSelection(.enabled)
                            Text("\(candidate.file):\(candidate.lineStart)–\(candidate.lineEnd)")
                                .font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary)
                            Text("\(candidate.harness) :: \(candidate.testName)")
                                .font(.caption).textSelection(.enabled)
                        }.padding(20)
                        Divider()
                        TrialPanel(model: model)
                    }.frame(minWidth: 450, maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ContentUnavailableView("Select a function", systemImage: "cursorarrow")
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .onChange(of: workload) {
                if !candidates.contains(where: { $0.id == model.candidateID }) {
                    model.candidateID = candidates.first?.id
                }
            }
            .onChange(of: model.report?.run?.id) { workload = "" }
        }
    }

    private func outcome(_ id: Int64) -> String {
        model.report?.trials.last { $0.candidateId == id }?.status ?? "Not tried"
    }
}

struct TrialPanel: View {
    let model: AppModel
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                if model.trials.isEmpty {
                    ContentUnavailableView("No trial result", systemImage: "clock",
                                           description: Text("This candidate has not completed a trial."))
                }
                ForEach(model.trials) { trial in
                    VStack(alignment: .leading, spacing: 14) {
                        HStack {
                            Label(trial.status.capitalized,
                                  systemImage: trial.status == "accepted" ? "checkmark.circle.fill" : "info.circle")
                                .font(.headline).foregroundStyle(trial.status == "accepted" ? .green : .secondary)
                            Spacer()
                            Text("Trial \(trial.id)").font(.caption).foregroundStyle(.secondary)
                        }
                        if let reason = trial.reason { Text(reason).textSelection(.enabled) }
                        if let summary = trial.modelSummary { Text(summary).textSelection(.enabled) }
                        Grid(alignment: .leading, horizontalSpacing: 30, verticalSpacing: 10) {
                            GridRow { Text("Guest instructions"); Text("Before"); Text("After") }
                                .font(.caption).foregroundStyle(.secondary)
                            GridRow {
                                Text("Measured workload")
                                Text(trial.baselineCount.map { $0.formatted() } ?? "Not measured")
                                Text(trial.insnCount.map { $0.formatted() } ?? "Not measured")
                            }.monospacedDigit()
                            if let ratio = trial.improvementRatio {
                                GridRow {
                                    Text("Reduction")
                                    Text(ratio, format: .percent.precision(.fractionLength(2)))
                                }
                            }
                        }
                        if trial.memoryBeforeJson != nil || trial.memoryAfterJson != nil {
                            LabeledContent("Memory before", value: memory(trial.memoryBeforeJson))
                            LabeledContent("Memory after", value: memory(trial.memoryAfterJson))
                        }
                        Label(trial.hostCheckPassed ? "Package test check passed" : "Package test check not passed",
                              systemImage: trial.hostCheckPassed ? "checkmark.circle" : "minus.circle")
                        Label(trial.stdoutMatched ? "Output check passed" : "Output check not passed",
                              systemImage: trial.stdoutMatched ? "checkmark.circle" : "minus.circle")
                        if let sha = model.report?.commits[String(trial.id)] {
                            LabeledContent("Commit", value: sha).textSelection(.enabled)
                            Text("Changes can depend on earlier commits on noctum/perf. Apply them in commit order.")
                                .font(.caption).foregroundStyle(.secondary)
                        } else if trial.status == "accepted" {
                            Text("Commit pending or unavailable.").font(.caption)
                        }
                        if let diff = trial.unifiedDiff, !diff.isEmpty {
                            Text("Proposed change").font(.headline)
                            DiffView(diff: diff)
                        } else { Text("No saved diff.").foregroundStyle(.secondary) }
                        if let output = trial.toolOutput, !output.isEmpty {
                            DisclosureGroup("Tool output") {
                                Text(output).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                        if let analysis = trial.analysisJson {
                            DisclosureGroup("Source findings") {
                                Text(analysis).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                            }
                        }
                        Text("Instruction reductions do not establish elapsed-time improvements.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Divider()
                }
            }.padding(20)
        }
    }

    private func memory(_ json: String?) -> String {
        guard let data = json?.data(using: .utf8),
              let values = try? JSONDecoder().decode([String: UInt64].self, from: data),
              let allocations = values["allocations"], let bytes = values["allocated_bytes"]
        else { return "Not measured" }
        return "\(allocations.formatted()) requests · \(bytes.formatted()) requested bytes"
    }
}

struct DiffView: View {
    let diff: String
    var body: some View {
        ScrollView(.horizontal) {
            Text(styled).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                .padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }.background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 8))
    }

    private var styled: AttributedString {
        var result = AttributedString()
        for line in diff.components(separatedBy: "\n") {
            var text = AttributedString(line + "\n")
            if line.hasPrefix("+") { text.foregroundColor = .green }
            else if line.hasPrefix("-") { text.foregroundColor = .red }
            else if line.hasPrefix("@@") { text.foregroundColor = .secondary }
            result.append(text)
        }
        return result
    }
}
