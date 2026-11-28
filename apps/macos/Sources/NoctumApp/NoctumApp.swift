import AppKit
import SwiftUI

@main
struct NoctumApp: App {
    @State private var model = AppModel()

    var body: some Scene {
        WindowGroup {
            WorkspaceView(model: model)
                .frame(minWidth: 1050, minHeight: 680)
                .onAppear {
                    NSApplication.shared.setActivationPolicy(.regular)
                    NSApplication.shared.activate(ignoringOtherApps: true)
                }
        }
        .defaultSize(width: 1320, height: 850)
        Settings {
            ConnectionSettings(model: model)
        }
    }
}

enum Workspace: String, CaseIterable, Identifiable {
    case campaigns = "Campaigns", review = "Review", code = "Code"
    var id: Self { self }
    var icon: String {
        switch self {
        case .campaigns: "moon.stars"
        case .review: "checkmark.rectangle"
        case .code: "curlybraces"
        }
    }
}

struct WorkspaceView: View {
    @Bindable var model: AppModel
    @State private var workspace = Workspace.campaigns

    var body: some View {
        NavigationSplitView {
            VStack(alignment: .leading, spacing: 0) {
                Label("Noctum", systemImage: "moon.fill")
                    .font(.title2.bold()).padding(20)
                Picker("View", selection: $workspace) {
                    ForEach(Workspace.allCases) { item in
                        Label(item.rawValue, systemImage: item.icon).tag(item)
                    }
                }
                .pickerStyle(.inline).padding(.horizontal, 12)
                List(selection: $model.repositoryID) {
                    Section("Repositories") {
                        ForEach(model.repositories) { repo in
                            VStack(alignment: .leading, spacing: 4) {
                                Label(repo.name, systemImage: repo.enabled ? "folder" : "pause.circle")
                                Text(repo.path).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            }.padding(.vertical, 4).tag(repo.id)
                        }
                    }
                }
                VStack(alignment: .leading, spacing: 8) {
                    Label(model.status?.phase.capitalized ?? "Disconnected",
                          systemImage: model.active ? "circle.dotted.circle" : "circle")
                    Text(model.status?.detail ?? "Local measurement and review")
                        .font(.caption).foregroundStyle(.secondary).lineLimit(3)
                    SettingsLink { Label("Connection", systemImage: "network") }
                        .buttonStyle(.plain).font(.caption)
                }.padding(16)
            }
            .navigationSplitViewColumnWidth(min: 210, ideal: 250, max: 330)
        } detail: {
            VStack(spacing: 0) {
                if let error = model.connectionError {
                    ContentUnavailableView {
                        Label("Start the Noctum daemon", systemImage: "network.slash")
                    } description: {
                        Text("Run noctum in Terminal, then connect to its local address.")
                        Text(error).font(.caption)
                    } actions: {
                        Button("Try again") { Task { await model.refresh() } }
                        SettingsLink { Text("Connection settings") }
                    }
                } else if model.repository == nil {
                    ContentUnavailableView("Add a repository", systemImage: "folder.badge.plus",
                                           description: Text("Run noctum init in a Rust repository. Then refresh this view."))
                } else {
                    if let error = model.actionError { banner(error, color: .red) }
                    if let notice = model.notice {
                        HStack {
                            Text(notice)
                            Spacer()
                            Button("Dismiss", systemImage: "xmark") { model.notice = nil }.labelStyle(.iconOnly)
                        }.padding(10).background(.blue.opacity(0.08))
                    }
                    switch workspace {
                    case .campaigns: CampaignView(model: model)
                    case .review: CandidateWorkspace(model: model)
                    case .code: CodeWorkspace(model: model)
                    }
                }
            }
            .navigationTitle(model.repository?.name ?? "Noctum")
            .toolbar {
                ToolbarItemGroup {
                    Button("Refresh", systemImage: "arrow.clockwise") {
                        Task {
                            await model.refresh()
                            if workspace == .code { await model.loadFiles(); await model.loadFile() }
                        }
                    }
                        .disabled(model.loading)
                    Button("Run repository", systemImage: "play.fill") { Task { await model.run(all: false) } }
                        .disabled(model.active || model.sending || model.status == nil || model.repository?.enabled != true)
                    Menu {
                        Button("Run all enabled repositories") { Task { await model.run(all: true) } }
                    } label: { Image(systemName: "ellipsis.circle") }
                        .disabled(model.active || model.sending || model.status == nil || !model.repositories.contains { $0.enabled })
                    Button("Stop campaign", systemImage: "stop.fill") { Task { await model.stop() } }
                        .disabled(!model.active || model.sending)
                }
            }
        }
        .task {
            while !Task.isCancelled {
                await model.refresh()
                do { try await Task.sleep(for: .seconds(3)) } catch { break }
            }
        }
        .task(id: model.repositoryID) {
            model.clearFiles()
            model.report = nil
            model.candidateID = nil
            model.source = nil
            await model.loadReport()
        }
        .task(id: model.candidateID) { await model.loadSource() }
    }

    private func banner(_ text: String, color: Color) -> some View {
        HStack { Image(systemName: "exclamationmark.circle"); Text(text); Spacer() }
            .padding(10).foregroundStyle(color).background(color.opacity(0.08))
    }
}

struct ConnectionSettings: View {
    @Bindable var model: AppModel
    var body: some View {
        Form {
            TextField("Daemon address", text: $model.address)
            Text("Start the daemon with noctum. Use the address in its web configuration.")
                .font(.caption).foregroundStyle(.secondary)
            Button("Connect") { Task { await model.connect() } }.disabled(model.loading)
            if let error = model.connectionError { Text(error).foregroundStyle(.red).font(.caption) }
        }.padding(24).frame(width: 460)
    }
}

struct CampaignView: View {
    let model: AppModel
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Campaigns").font(.largeTitle.bold())
                    Text("Run measured searches. Review the evidence for each change.").foregroundStyle(.secondary)
                }
                HStack(alignment: .top, spacing: 16) {
                    metric("Daemon", value: model.status?.phase.capitalized ?? "Unknown")
                    metric("Model", value: model.status?.model ?? "Unknown")
                    metric("Worker", value: model.status?.qemu ?? "Unknown")
                }
                if let report = model.report, let run = report.run {
                    GroupBox(report.campaign == nil ? "Latest run · \(run.id)" : "Latest campaign") {
                        VStack(alignment: .leading, spacing: 10) {
                            if let campaign = report.campaign {
                                LabeledContent("Campaign result", value: campaign.status)
                                LabeledContent("Campaign started", value: campaign.startedAt)
                                LabeledContent("Campaign base", value: campaign.baseCommit)
                                LabeledContent("Latest pass", value: "\(run.id)")
                            }
                            LabeledContent("Pass result", value: run.status)
                            LabeledContent("Pass started", value: run.startedAt)
                            LabeledContent("Pass finished", value: run.finishedAt ?? "Active")
                            LabeledContent("Base commit", value: run.gitSha)
                            LabeledContent("Target", value: run.target)
                            LabeledContent("Counter profile", value: run.measurementProfile.isEmpty ? "legacy-tb-v1" : run.measurementProfile)
                            if let error = run.error { Text(error).foregroundStyle(.red) }
                        }.padding(8).textSelection(.enabled)
                    }
                    HStack(spacing: 16) {
                        metric("Candidates", value: "\(report.candidates.count)")
                        metric("Accepted changes", value: "\(report.trials.filter { $0.status == "accepted" }.count)")
                        if let campaign = report.campaign {
                            metric("Accepted workloads", value: "\(campaign.summary.acceptedWorkloads)")
                        }
                        metric("Other trials", value: "\(report.trials.filter { $0.status != "accepted" }.count)")
                    }
                    Text(report.campaign == nil ? "Counts cover the latest run." : "Counts cover all campaign passes.").font(.caption).foregroundStyle(.secondary)
                    GroupBox("Latest baseline workloads") {
                        if report.baselines.isEmpty {
                            Text("No baseline results.").foregroundStyle(.secondary).padding()
                        } else {
                            VStack(spacing: 0) {
                                ForEach(report.baselines) { baseline in
                                    HStack(alignment: .top) {
                                        VStack(alignment: .leading, spacing: 4) {
                                            Text(baseline.testName).font(.system(.body, design: .monospaced))
                                            Text(baseline.harness).font(.caption).foregroundStyle(.secondary)
                                            if let reason = baseline.reason { Text(reason).font(.caption) }
                                        }
                                        Spacer()
                                        VStack(alignment: .trailing, spacing: 4) {
                                            Text(baseline.status)
                                            Text(baseline.insnCount.map { "\($0.formatted()) instructions" } ?? "Not measured")
                                                .font(.caption).foregroundStyle(.secondary)
                                        }
                                    }.padding(10)
                                    Divider()
                                }
                            }
                        }
                    }
                } else {
                    ContentUnavailableView("No campaign results", systemImage: "moon.stars",
                                           description: Text("Start a run for this repository. The run uses committed source and the current configuration."))
                }
                Text("Instruction counts describe the Linux guest workload. They do not establish macOS execution time.")
                    .font(.caption).foregroundStyle(.secondary)
            }.padding(28).frame(maxWidth: 1100, alignment: .leading)
        }
    }

    private func metric(_ name: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(name).font(.caption).foregroundStyle(.secondary)
            Text(value).font(.title2.weight(.semibold))
        }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 12))
    }
}
