import SwiftUI

struct CampaignView: View {
    let model: AppModel
    var openReview: () -> Void = {}

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                HStack(alignment: .top) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Campaigns").font(.largeTitle.bold())
                        Text("Run measured searches. Review the evidence for each change.").foregroundStyle(.secondary)
                    }
                    Spacer()
                    if let updated = model.reportUpdated {
                        VStack(alignment: .trailing, spacing: 4) {
                            Text("Results updated").font(.caption).foregroundStyle(.secondary)
                            Text(updated, style: .time).font(.caption.monospacedDigit())
                        }
                    }
                }
                if model.active { ActivityPanel(model: model) }
                HStack(alignment: .top, spacing: 16) {
                    metric("Daemon", value: model.status?.phase.replacingOccurrences(of: "_", with: " ").capitalized ?? "Unknown", icon: "waveform.path")
                    metric("Model", value: model.status?.model ?? "Unknown", icon: "cpu")
                    metric("Worker", value: model.status?.qemu ?? "Unknown", icon: "desktopcomputer")
                }
                if let report = model.report, let run = report.run {
                    GroupBox {
                        VStack(alignment: .leading, spacing: 16) {
                            HStack {
                                VStack(alignment: .leading, spacing: 6) {
                                    Text(report.campaign == nil ? "Latest run · \(run.id)" : "Latest campaign").font(.headline)
                                    Text("Started \(DisplayDate.text(report.campaign?.startedAt ?? run.startedAt))")
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                StatusBadge(status: report.campaign?.status ?? run.status)
                            }
                            if let error = run.error {
                                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red).textSelection(.enabled)
                            }
                            DisclosureGroup("Run details") {
                                VStack(spacing: 10) {
                                    if let campaign = report.campaign {
                                        LabeledContent("Campaign base", value: campaign.baseCommit)
                                        LabeledContent("Latest pass", value: "\(run.id)")
                                    }
                                    LabeledContent("Pass result") { StatusBadge(status: run.status) }
                                    LabeledContent("Pass started", value: DisplayDate.text(run.startedAt))
                                    LabeledContent("Pass finished", value: run.finishedAt.map(DisplayDate.text) ?? "Not finished")
                                    LabeledContent("Base commit", value: run.gitSha)
                                    LabeledContent("Target", value: run.target)
                                    LabeledContent("Counter profile", value: run.measurementProfile.isEmpty ? "legacy-tb-v1" : run.measurementProfile)
                                }.font(.callout).padding(.top, 10).textSelection(.enabled)
                            }
                        }.padding(12)
                    }
                    HStack(spacing: 16) {
                        metric("Candidates", value: report.candidates.count.formatted(), icon: "curlybraces")
                        metric("Accepted changes", value: report.trials.filter { $0.status == "accepted" }.count.formatted(), icon: "checkmark.circle")
                        if let campaign = report.campaign {
                            metric("Accepted workloads", value: campaign.summary.acceptedWorkloads.formatted(), icon: "checklist")
                        }
                        metric("Other trials", value: report.trials.filter { $0.status != "accepted" }.count.formatted(), icon: "doc.text.magnifyingglass")
                    }
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("\(report.completedTrials) completed trials · \(report.trials.count - report.completedTrials) pending or incomplete")
                            Text(report.campaign == nil ? "Counts cover the latest run." : "Counts cover all campaign passes.")
                        }.font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Review candidates", systemImage: "arrow.right") { openReview() }
                            .disabled(report.candidates.isEmpty)
                    }
                    GroupBox {
                        VStack(alignment: .leading, spacing: 16) {
                            HStack {
                                Text("Latest baseline workloads").font(.headline)
                                Spacer()
                                Text("\(report.baselines.filter { $0.insnCount != nil }.count) of \(report.baselines.count) with counts")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            if report.baselines.isEmpty {
                                Text("No baseline results.").foregroundStyle(.secondary).padding(.vertical, 12)
                            } else {
                                ForEach(report.baselines) { baseline in
                                    Divider()
                                    HStack(alignment: .top, spacing: 16) {
                                        VStack(alignment: .leading, spacing: 5) {
                                            Text(baseline.testName).font(.system(.body, design: .monospaced)).textSelection(.enabled)
                                            Text(baseline.harness).font(.caption).foregroundStyle(.secondary)
                                            if let reason = baseline.reason { Text(reason).font(.caption).textSelection(.enabled) }
                                        }
                                        Spacer()
                                        VStack(alignment: .trailing, spacing: 6) {
                                            StatusBadge(status: baseline.status)
                                            Text(baseline.insnCount.map { "\($0.formatted()) instructions" } ?? "Not measured")
                                                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                        }
                                    }
                                }
                            }
                        }.padding(12)
                    }
                } else if model.report == nil && model.reportError == nil {
                    ProgressView("Load results").frame(maxWidth: .infinity).padding(40)
                } else {
                    ContentUnavailableView("No campaign results", systemImage: "moon.stars",
                                           description: Text("Start a run for this repository. The run uses committed source and the current configuration."))
                }
                Label("Instruction counts describe the Linux guest workload. They do not establish macOS execution time.", systemImage: "info.circle")
                    .font(.caption).foregroundStyle(.secondary)
            }.padding(28).frame(maxWidth: 1100, alignment: .leading)
        }
    }

    private func metric(_ name: String, value: String, icon: String) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(name, systemImage: icon).font(.caption).foregroundStyle(.secondary)
            Text(value).font(.title2.weight(.semibold)).monospacedDigit()
                .lineLimit(2).help(value).textSelection(.enabled)
        }.frame(maxWidth: .infinity, minHeight: 64, alignment: .topLeading).padding(16)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 12))
    }
}
