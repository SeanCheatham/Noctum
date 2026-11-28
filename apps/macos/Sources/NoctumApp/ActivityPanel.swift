import SwiftUI

struct ActivityPanel: View {
    let model: AppModel

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    ProgressView().controlSize(.small)
                    Text(model.stopping ? "Stop requested" : "Campaign in progress").font(.headline)
                    Spacer()
                    if let activity = model.status?.activity {
                        TimelineView(.periodic(from: .now, by: 1)) { context in
                            let seconds = activity.elapsedSeconds + max(0, context.date.timeIntervalSince(model.lastUpdated ?? context.date))
                            Text("Elapsed \(ProgressDisplay.elapsed(seconds))").font(.callout.monospacedDigit())
                        }
                    }
                }
                if let activity = model.status?.activity {
                    LabeledContent("Requested repositories", value: activity.repositoryPath ?? "All enabled repositories")
                        .font(.callout).textSelection(.enabled)
                }
                LabeledContent("Phase", value: ProgressDisplay.phase(model.status?.phase ?? "idle", stopping: model.stopping))
                    .font(.callout)
                if let detail = model.status?.detail, model.status?.phase != "idle", !detail.isEmpty {
                    VStack(alignment: .leading, spacing: 5) {
                        Text("Current operation").font(.caption).foregroundStyle(.secondary)
                        Text(detail).font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                    }
                }
                Text(model.stopping
                     ? "Noctum is stopping the worker and restoring source. Wait for cleanup to finish."
                     : "Workloads and trials can change during a campaign. A total completion estimate is not available.")
                    .font(.caption).foregroundStyle(.secondary)
            }.padding(12)
        }
    }
}

enum ProgressDisplay {
    static func phase(_ phase: String, stopping: Bool) -> String {
        if stopping { return "Stopping and cleanup" }
        switch phase {
        case "preparing": return "Prepare tools and worker"
        case "building": return "Build repository"
        case "analyzing": return "Check source"
        case "measuring": return "Measure workload"
        case "inferring": return "Request a model change"
        case "checking": return "Check tests and output"
        case "checking_regressions": return "Check other workloads"
        case "idle": return "Start or finish campaign"
        default: return phase.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    static func elapsed(_ seconds: Double) -> String {
        guard seconds.isFinite else { return "Unknown" }
        let total = Int(min(max(0, seconds), 315_360_000))
        return String(format: "%02d:%02d:%02d", total / 3600, total / 60 % 60, total % 60)
    }
}
