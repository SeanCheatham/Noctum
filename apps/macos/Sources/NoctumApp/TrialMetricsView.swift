import Foundation
import SwiftUI

struct ResourceComparison: Identifiable {
    let name: String
    let before: UInt64?
    let after: UInt64?
    var id: String { name }

    var direction: Int? {
        guard let before, let after else { return nil }
        return after == before ? 0 : after > before ? 1 : -1
    }

    var change: String {
        guard let before, let after else { return "Not measured" }
        if before == after { return "No change" }
        let delta = after > before ? after - before : before - after
        let amount = "\(delta.formatted()) \(after > before ? "more" : "fewer")"
        guard before > 0 else { return "\(amount) · zero baseline" }
        let percent = (Double(delta) / Double(before)).formatted(.percent.precision(.fractionLength(2)))
        return "\(amount) (\(percent))"
    }

    static func rows(for trial: Trial) -> [ResourceComparison] {
        var rows = [ResourceComparison(name: "Guest instructions", before: count(trial.baselineCount), after: count(trial.insnCount))]
        if trial.memoryBeforeJson != nil || trial.memoryAfterJson != nil {
            let before = memory(trial.memoryBeforeJson)
            let after = memory(trial.memoryAfterJson)
            rows.append(ResourceComparison(name: "Allocation requests", before: before?.allocations, after: after?.allocations))
            rows.append(ResourceComparison(name: "Requested bytes", before: before?.allocatedBytes, after: after?.allocatedBytes))
        }
        return rows
    }

    private static func count(_ value: Int64?) -> UInt64? {
        value.flatMap { $0 >= 0 ? UInt64($0) : nil }
    }

    private struct Memory: Decodable {
        let allocations: UInt64
        let allocatedBytes: UInt64
    }

    private static func memory(_ json: String?) -> Memory? {
        guard let data = json?.data(using: .utf8) else { return nil }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try? decoder.decode(Memory.self, from: data)
    }
}

struct TrialMetricsView: View {
    let trial: Trial

    var body: some View {
        ScrollView(.horizontal) {
            Grid(alignment: .leading, horizontalSpacing: 20, verticalSpacing: 12) {
                GridRow {
                    Text("Resource")
                    Text("Before")
                    Text("After")
                    Text("Change")
                }.foregroundStyle(.secondary)
                ForEach(ResourceComparison.rows(for: trial)) { row in
                    GridRow {
                        Text(row.name)
                        Text(row.before?.formatted() ?? "Not measured")
                        Text(row.after?.formatted() ?? "Not measured")
                        Text(row.change).foregroundStyle(row.direction == -1 ? Color.green : row.direction == 1 ? .orange : .secondary)
                    }
                }
            }.font(.caption).monospacedDigit().padding(12)
        }
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 8))
        .textSelection(.enabled)
    }
}
