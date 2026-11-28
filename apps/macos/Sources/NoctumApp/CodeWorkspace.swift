import AppKit
import SwiftUI

struct CodeWorkspace: View {
    @Bindable var model: AppModel
    var openReview: () -> Void = {}
    @State private var filter = ""
    @State private var measured = false
    @State private var findRequest = 0

    private var paths: [String] {
        model.files.filter { filter.isEmpty || $0.localizedCaseInsensitiveContains(filter) }
    }

    private var candidates: [Candidate] {
        model.fileCandidates
    }

    private var heat: FileHeat {
        let files = Set(model.files)
        return FileHeat(candidates: model.heatCandidates.filter { files.contains($0.file) })
    }

    private var candidate: Candidate? {
        candidates.first { $0.id == model.candidateID }
    }

    private var snapshot: SourceSnapshot? {
        guard let candidate, model.sourceCandidateID == candidate.id else { return nil }
        return model.source
    }

    private var hasHeat: Bool {
        guard let snapshot else { return false }
        return measured || model.file.map { snapshot.source.utf8.elementsEqual($0.source.utf8) } == true
    }

    var body: some View {
        HSplitView {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text("Files").font(.headline)
                    Spacer()
                    Button("Refresh files", systemImage: "arrow.clockwise") {
                        Task { await model.loadFiles(); await model.loadFile() }
                    }.labelStyle(.iconOnly).disabled(model.filesLoading)
                }.padding(16)
                TextField("Filter files", text: $filter).textFieldStyle(.roundedBorder)
                    .padding(.horizontal, 12).padding(.bottom, 10)
                if let error = model.treeError {
                    Text(error).foregroundStyle(.red).font(.caption).padding(12)
                }
                if model.filesLoading && model.files.isEmpty {
                    ProgressView("Load files").frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    List(selection: $model.filePath) {
                        OutlineGroup(FileNode.tree(paths: paths), children: \.children) { node in
                            HStack {
                                Label(node.name, systemImage: node.children == nil ? "doc.text" : "folder")
                                Spacer(minLength: 6)
                                let count = heat.count(at: node.id)
                                if count > 0 {
                                    Label("\(count)", systemImage: "flame.fill")
                                        .font(.caption).monospacedDigit().foregroundStyle(.orange)
                                        .help("\(count) measured candidates in saved history.")
                                        .accessibilityLabel("Heat: \(count) measured candidates")
                                }
                            }.tag(node.id).selectionDisabled(node.children != nil)
                        }
                    }
                    if paths.isEmpty {
                        Text("No matching files.").font(.caption).foregroundStyle(.secondary).padding()
                    }
                    Label("Measured candidates", systemImage: "flame.fill")
                        .font(.caption).foregroundStyle(.secondary).padding(12)
                }
            }.frame(minWidth: 220, idealWidth: 270, maxWidth: 380)
            VStack(alignment: .leading, spacing: 0) {
                if let path = model.filePath {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack {
                            Label(path, systemImage: "doc.text").font(.system(.body, design: .monospaced))
                                .textSelection(.enabled)
                            Spacer()
                            if model.codeTarget?.id == candidate?.id, candidate != nil {
                                Button("Back to Review", systemImage: "arrow.uturn.backward") { openReview() }
                            }
                            Text("Read-only").font(.caption).foregroundStyle(.secondary)
                            Button("Find in source", systemImage: "magnifyingglass") { findRequest &+= 1 }
                                .labelStyle(.iconOnly).keyboardShortcut("f", modifiers: .command)
                                .help("Find in source (⌘F)").disabled(displayedSource == nil)
                            Button("Copy source", systemImage: "doc.on.doc") {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(displayedSource ?? "", forType: .string)
                            }.labelStyle(.iconOnly).disabled(displayedSource == nil)
                        }
                        if !candidates.isEmpty {
                            Picker("Function / workload", selection: Binding(get: { candidate?.id }, set: { model.candidateID = $0 })) {
                                Text("No heat").tag(nil as Int64?)
                                ForEach(candidates) { item in
                                    Text("\(item.symbol) · \(item.harness) :: \(item.testName)")
                                        .tag(Optional(item.id))
                                }
                            }
                        }
                        HStack {
                            Text(measured && snapshot != nil ? "Measured source" : "Working source")
                                .font(.caption).foregroundStyle(.secondary)
                            Spacer()
                            if snapshot != nil {
                                Toggle("Show measured source", isOn: $measured).toggleStyle(.switch).controlSize(.small)
                            }
                        }
                        if hasHeat, let candidate {
                            HStack {
                                Label("Function heat", systemImage: "flame")
                                Text(candidate.exclusiveCount, format: .number)
                                Text("guest instructions")
                                Text(candidate.share, format: .percent.precision(.fractionLength(1)))
                            }.font(.caption)
                            Text("Colour marks the full function. Scale: 0–100% of this workload.")
                                .font(.caption).foregroundStyle(.secondary)
                            if measured, let snapshot {
                                Text("File hash · \(snapshot.fileBlob)")
                                    .font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary)
                                    .lineLimit(1).textSelection(.enabled)
                            }
                        } else if candidate != nil {
                            if model.sourceLoading {
                                ProgressView("Load measured source").controlSize(.small).font(.caption)
                            } else if let error = model.sourceError, snapshot == nil {
                                HStack(alignment: .top) {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text("Measured source is unavailable. Working source has no heat.")
                                        Text(error).foregroundStyle(.secondary).textSelection(.enabled)
                                    }
                                    Spacer()
                                    Button("Retry measured source") { Task { await model.loadSource() } }
                                }.font(.caption)
                            } else {
                                Text(snapshot == nil
                                     ? "No saved measured source for this candidate. Working source has no heat."
                                     : "The working file differs from the measured source. Heat is hidden.")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        } else {
                            Text("No heat selected for this file.").font(.caption).foregroundStyle(.secondary)
                        }
                    }.padding(16).background(.bar)
                    Divider()
                    if let source = displayedSource {
                        SourceView(source: source,
                                   firstLine: hasHeat ? (candidate?.lineStart ?? 0) : 0,
                                   lastLine: hasHeat ? (candidate?.lineEnd ?? 0) : 0,
                                   share: hasHeat ? (candidate?.share ?? 0) : 0,
                                   findRequest: findRequest)
                    } else if let error = model.fileError {
                        ContentUnavailableView {
                            Label("Cannot open file", systemImage: "doc.questionmark")
                        } description: {
                            Text(error)
                        } actions: {
                            Button("Retry file") { Task { await model.loadFile() } }
                        }.frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else {
                        ProgressView("Load source").frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                } else {
                    ContentUnavailableView("Select a file", systemImage: "doc.text",
                                           description: Text("Browse repository files without running a campaign."))
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }.frame(minWidth: 450, maxWidth: .infinity, maxHeight: .infinity)
        }
        .task(id: model.repositoryID) { filter = ""; await model.loadFiles() }
        .task(id: model.filePath) {
            measured = model.codeTarget != nil && model.codeTarget?.file == model.filePath
            await model.loadFile()
        }
        .onChange(of: model.candidateID) { measured = model.codeTarget?.id == model.candidateID }
        .onChange(of: model.report?.candidates.map(\.id)) {
            Task { await model.loadFiles() }
        }
    }

    private var displayedSource: String? {
        if measured, let snapshot { return snapshot.source }
        return model.file?.source
    }
}
