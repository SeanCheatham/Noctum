import AppKit
import SwiftUI

struct CandidateWorkspace: View {
    @Bindable var model: AppModel
    var openCode: (Candidate) -> Void = { _ in }
    @State private var query = CandidateQuery()

    private var workloads: [String] {
        Array(Set(model.report?.candidates.map { "\($0.harness) :: \($0.testName)" } ?? [])).sorted()
    }

    private var candidates: [Candidate] {
        query.apply(to: model.report?.candidates ?? [], trials: model.report?.trials ?? [])
    }

    var body: some View {
        if model.report?.candidates.isEmpty != false {
            ContentUnavailableView("No candidates", systemImage: "curlybraces",
                                   description: Text("Run a campaign with an eligible workload. Candidates appear after baseline measurement."))
        } else {
            HSplitView {
                VStack(alignment: .leading, spacing: 0) {
                    VStack(alignment: .leading, spacing: 12) {
                        HStack {
                            Text("Candidates").font(.headline)
                            Spacer()
                            Text("\(candidates.count) of \(model.report?.candidates.count ?? 0)")
                                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        }
                        TextField("Search functions or paths", text: $query.search)
                            .textFieldStyle(.roundedBorder)
                            .accessibilityLabel("Search candidates")
                        Picker("Workload", selection: $query.workload) {
                            Text("All workloads").tag("")
                            ForEach(workloads, id: \.self) { Text($0).tag($0) }
                        }
                        Picker("Result", selection: $query.result) {
                            ForEach(CandidateResult.allCases) { Text($0.rawValue).tag($0) }
                        }
                        Picker("Sort by", selection: $query.order) {
                            ForEach(CandidateOrder.allCases) { Text($0.rawValue).tag($0) }
                        }
                    }.padding(16)
                    List(selection: $model.candidateID) {
                        ForEach(candidates) { candidate in
                            VStack(alignment: .leading, spacing: 7) {
                                Text(candidate.symbol).font(.system(.body, design: .monospaced).weight(.medium))
                                Text(candidate.file).font(.caption).foregroundStyle(.secondary)
                                HStack {
                                    Text("\(candidate.share.formatted(.percent.precision(.fractionLength(1)))) of workload")
                                    Spacer()
                                }.font(.caption)
                                StatusBadge(status: outcome(candidate.id))
                                GeometryReader { geometry in
                                    RoundedRectangle(cornerRadius: 2).fill(.orange.opacity(0.6))
                                        .frame(width: geometry.size.width * min(max(candidate.share, 0), 1))
                                }.frame(height: 3)
                                    .background(.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 2))
                                    .accessibilityHidden(true)
                            }.padding(.vertical, 6).tag(candidate.id)
                        }
                    }
                    if candidates.isEmpty {
                        VStack(spacing: 10) {
                            Text("No matching candidates").font(.callout)
                            Button("Clear filters") { query = CandidateQuery() }
                        }.frame(maxWidth: .infinity).padding(16)
                    }
                }.frame(minWidth: 240, idealWidth: 290, maxWidth: 400)
                if let candidate = model.candidate {
                    VStack(alignment: .leading, spacing: 0) {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Button("Previous function", systemImage: "chevron.up") { moveSelection(-1) }
                                    .disabled(candidates.first?.id == candidate.id || !candidates.contains { $0.id == candidate.id })
                                Button("Next function", systemImage: "chevron.down") { moveSelection(1) }
                                    .disabled(candidates.last?.id == candidate.id || !candidates.contains { $0.id == candidate.id })
                                Spacer()
                                Button("Open in Code", systemImage: "curlybraces") { openCode(candidate) }
                                    .help("Open saved measured source for this candidate.")
                            }.controlSize(.small)
                            Text(candidate.symbol).font(.title2.bold()).textSelection(.enabled)
                            Text("\(candidate.file):\(candidate.lineStart)–\(candidate.lineEnd)")
                                .font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary)
                            Text("\(candidate.harness) :: \(candidate.testName)")
                                .font(.caption).textSelection(.enabled)
                            HStack(spacing: 16) {
                                Label("\(candidate.exclusiveCount.formatted()) instructions", systemImage: "flame")
                                Text("\(candidate.share.formatted(.percent.precision(.fractionLength(1)))) of workload")
                                Spacer()
                                Text("\(model.trials.count) trials")
                            }.font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        }.padding(20)
                        Divider()
                        TrialPanel(model: model)
                    }.frame(minWidth: 450, maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ContentUnavailableView("Select a function", systemImage: "cursorarrow")
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .onChange(of: candidates.map(\.id), initial: true) {
                if !candidates.contains(where: { $0.id == model.candidateID }) {
                    model.candidateID = candidates.first?.id
                }
            }
            .onChange(of: workloads, initial: true) {
                if !workloads.contains(query.workload) { query.workload = "" }
            }
        }
    }

    private func moveSelection(_ offset: Int) {
        guard let index = candidates.firstIndex(where: { $0.id == model.candidateID }),
              candidates.indices.contains(index + offset) else { return }
        model.candidateID = candidates[index + offset].id
    }

    private func outcome(_ id: Int64) -> String {
        CandidateQuery.outcome(for: id, trials: model.report?.trials ?? [])
    }
}

struct TrialPanel: View {
    let model: AppModel
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                if let report = model.report, let order = report.commitOrder, !order.isEmpty {
                    CommitOrderPanel(report: report)
                }
                if model.trials.isEmpty {
                    ContentUnavailableView("No trial result", systemImage: "clock",
                                           description: Text("This candidate has not completed a trial."))
                }
                ForEach(model.trials) { trial in
                    VStack(alignment: .leading, spacing: 14) {
                        HStack {
                            StatusBadge(status: trial.status)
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
                            if let order = model.report?.commitOrder, let index = order.firstIndex(of: sha) {
                                Label("Commit \(index + 1) of \(order.count) in saved order", systemImage: "list.number")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            HStack {
                                LabeledContent("Commit", value: sha).textSelection(.enabled)
                                copyButton("Copy commit", value: sha)
                            }
                            Text("Changes can depend on earlier commits on noctum/perf. Apply them in commit order.")
                                .font(.caption).foregroundStyle(.secondary)
                        } else if trial.status == "accepted" {
                            Text("Commit pending or unavailable.").font(.caption)
                        }
                        if let diff = trial.unifiedDiff, !diff.isEmpty {
                            HStack {
                                Text("Proposed change").font(.headline)
                                Spacer()
                                copyButton("Copy diff", value: diff)
                            }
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

    private func copyButton(_ title: String, value: String) -> some View {
        Button(title, systemImage: "doc.on.doc") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(value, forType: .string)
        }.help(title)
    }

    private func memory(_ json: String?) -> String {
        guard let data = json?.data(using: .utf8),
              let values = try? JSONDecoder().decode([String: UInt64].self, from: data),
              let allocations = values["allocations"], let bytes = values["allocated_bytes"]
        else { return "Not measured" }
        return "\(allocations.formatted()) requests · \(bytes.formatted()) requested bytes"
    }
}

struct CommitOrderPanel: View {
    let report: CampaignReport
    @State var expanded = false

    var body: some View {
        GroupBox {
            DisclosureGroup("Saved commit order · \(report.commitOrder?.count ?? 0)", isExpanded: $expanded) {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Changes can depend on earlier commits. Review workload commits and apply changes in this order.")
                        .font(.caption).foregroundStyle(.secondary)
                    LabeledContent("Base", value: report.campaign?.baseCommit ?? report.run?.gitSha ?? "Unknown")
                        .font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                    ForEach(Array((report.commitOrder ?? []).enumerated()), id: \.offset) { index, sha in
                        HStack(alignment: .top, spacing: 10) {
                            Text("\(index + 1)").monospacedDigit().foregroundStyle(.secondary).frame(width: 24)
                            VStack(alignment: .leading, spacing: 4) {
                                Text(sha).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                                if let trial = report.trials.first(where: { report.commits[String($0.id)] == sha }) {
                                    Text("Change · trial \(trial.id)").font(.caption).foregroundStyle(.secondary)
                                } else {
                                    Text("Workload commit").font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                    Button("Copy commit order", systemImage: "doc.on.doc") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString((report.commitOrder ?? []).joined(separator: "\n"), forType: .string)
                    }
                    Text("Pending commits are not listed.").font(.caption).foregroundStyle(.secondary)
                }.padding(.top, 10).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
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
