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
    @State private var launchRepository: Repository?

    private var statusText: String {
        if let operation = model.daemonOperation { return operation }
        if model.daemonStopped { return "Daemon stopped" }
        if model.stopping { return "Stopping" }
        return model.status?.phase.replacingOccurrences(of: "_", with: " ").capitalized
            ?? (model.loading ? "Connecting" : "Disconnected")
    }

    var body: some View {
        NavigationSplitView {
            VStack(alignment: .leading, spacing: 0) {
                Label("Noctum", systemImage: "moon.fill")
                    .font(.title2.bold()).padding(20)
                List(selection: Binding<Workspace?>(
                    get: { workspace },
                    set: { if let selection = $0 { workspace = selection } }
                )) {
                    ForEach(Workspace.allCases) { item in
                        Label(item.rawValue, systemImage: item.icon).tag(item)
                    }
                }
                .listStyle(.sidebar)
                .scrollDisabled(true)
                .frame(height: 112)
                .accessibilityLabel("View")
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
                .listStyle(.sidebar)
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Circle().fill(model.status == nil ? Color.orange : Color.green).frame(width: 7, height: 7)
                        Text(statusText)
                        Spacer()
                        if model.loading { ProgressView().controlSize(.mini) }
                    }
                    Text(model.status?.detail ?? "Local measurement and review")
                        .font(.caption).foregroundStyle(.secondary).lineLimit(3)
                    if model.status != nil, let updated = model.lastUpdated {
                        Text("Connected · \(updated.formatted(date: .omitted, time: .standard))")
                            .font(.caption2).foregroundStyle(.secondary)
                            .help("The app checks for updates every three seconds.")
                    }
                    Menu("Daemon") {
                        Button("Start daemon") { Task { await model.controlDaemon(.start) } }
                            .disabled(model.status != nil)
                        Button("Stop daemon") { Task { await model.controlDaemon(.stop) } }
                            .disabled(model.status == nil)
                        Button("Restart daemon") { Task { await model.controlDaemon(.restart) } }
                            .disabled(model.status == nil)
                    }
                    .disabled(model.daemonOperation != nil || model.loading || model.sending)
                    SettingsLink { Label("Connection", systemImage: "network") }
                        .buttonStyle(.plain).font(.caption)
                }.padding(16)
            }
            .navigationSplitViewColumnWidth(min: 210, ideal: 250, max: 330)
        } detail: {
            VStack(spacing: 0) {
                if let error = model.daemonError {
                    banner(error, color: .red)
                }
                if let operation = model.daemonOperation {
                    ProgressView(operation).frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if model.daemonStopped {
                    ContentUnavailableView("Daemon stopped", systemImage: "stop.circle",
                                           description: Text("Select Start daemon in the Daemon menu."))
                } else if let error = model.connectionError {
                    ContentUnavailableView {
                        Label("Cannot connect to Noctum", systemImage: "network.slash")
                    } description: {
                        Text(error).font(.caption)
                    } actions: {
                        Button("Try again") { Task { await model.connect() } }
                        SettingsLink { Text("Connection settings") }
                    }
                } else if model.status == nil && model.loading {
                    ProgressView("Connect to Noctum").frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if model.repository == nil {
                    ContentUnavailableView("Add a repository", systemImage: "folder.badge.plus",
                                           description: Text("Run noctum init in a Rust repository. Then refresh this view."))
                } else {
                    if let error = model.actionError {
                        HStack {
                            Label(error, systemImage: "exclamationmark.circle")
                            Spacer()
                            Button("Dismiss", systemImage: "xmark") { model.actionError = nil }.labelStyle(.iconOnly)
                        }.padding(10).foregroundStyle(.red).background(.red.opacity(0.08))
                    }
                    if let error = model.reportError {
                        VStack(alignment: .leading, spacing: 4) {
                            banner("Cannot update results. \(error)", color: .orange)
                            if let updated = model.reportUpdated {
                                Text("Results from \(updated.formatted(date: .abbreviated, time: .standard)).")
                                    .font(.caption).foregroundStyle(.secondary).padding(.horizontal, 10)
                            }
                        }
                    }
                    if let notice = model.notice {
                        HStack {
                            Text(notice)
                            Spacer()
                            Button("Dismiss", systemImage: "xmark") { model.notice = nil }.labelStyle(.iconOnly)
                        }.padding(10).background(.blue.opacity(0.08))
                    }
                    switch workspace {
                    case .campaigns: CampaignView(model: model) { workspace = .review }
                    case .review:
                        CandidateWorkspace(model: model) { candidate in
                            model.openInCode(candidate)
                            workspace = .code
                        }.id(model.repositoryID)
                    case .code: CodeWorkspace(model: model) { workspace = .review }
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
                        .keyboardShortcut("r", modifiers: .command)
                        .help("Refresh results (⌘R)")
                        .disabled(model.loading)
                    Button("Run repository", systemImage: "play.fill") { launchRepository = model.repository }
                        .disabled(model.active || model.sending || model.status == nil || model.repository?.enabled != true)
                    Menu {
                        Button("Run all enabled repositories") { Task { await model.run(CampaignRunRequest()) } }
                    } label: { Image(systemName: "ellipsis.circle") }
                        .disabled(model.active || model.sending || model.status == nil || !model.repositories.contains { $0.enabled })
                    Button(model.stopping ? "Stopping…" : "Stop campaign", systemImage: "stop.fill") { Task { await model.stop() } }
                        .disabled(!model.active || model.sending || model.stopping)
                }
            }
            .disabled(model.daemonOperation != nil)
        }
        .sheet(item: $launchRepository) { repository in
            CampaignLaunchSheet(repository: repository) { request in
                Task { await model.run(request) }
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
            model.reportError = nil
            model.reportUpdated = nil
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
            Text("The app starts the daemon if needed. Use the address in its web configuration.")
                .font(.caption).foregroundStyle(.secondary)
            Button("Connect") { Task { await model.connect() } }.disabled(model.loading)
            if let error = model.connectionError { Text(error).foregroundStyle(.red).font(.caption) }
        }.disabled(model.daemonOperation != nil).padding(24).frame(width: 460)
    }
}
