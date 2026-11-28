import Foundation
import SwiftUI

enum CandidateResult: String, CaseIterable, Identifiable {
    case all = "All results", accepted = "Accepted", other = "Other trials", untried = "Not tried"
    var id: Self { self }
}

enum CandidateOrder: String, CaseIterable, Identifiable {
    case share = "Instruction share", name = "Function name", trials = "Trial count"
    var id: Self { self }
}

struct CandidateQuery {
    var search = ""
    var workload = ""
    var result = CandidateResult.all
    var order = CandidateOrder.share

    func apply(to candidates: [Candidate], trials: [Trial]) -> [Candidate] {
        let grouped = Dictionary(grouping: trials, by: \.candidateId)
        let terms = search.split(whereSeparator: \.isWhitespace).map(String.init)
        return candidates.filter { candidate in
            let records = grouped[candidate.id] ?? []
            let text = [candidate.symbol, candidate.file, candidate.harness, candidate.testName].joined(separator: " ")
            guard terms.allSatisfy({ text.localizedCaseInsensitiveContains($0) }),
                  workload.isEmpty || "\(candidate.harness) :: \(candidate.testName)" == workload else { return false }
            switch result {
            case .all: return true
            case .accepted: return records.contains { $0.status == "accepted" }
            case .other: return !records.isEmpty && !records.contains { $0.status == "accepted" }
            case .untried: return records.isEmpty
            }
        }.sorted { left, right in
            switch order {
            case .share:
                if left.share != right.share { return left.share > right.share }
            case .name:
                let comparison = left.symbol.localizedStandardCompare(right.symbol)
                if comparison != .orderedSame { return comparison == .orderedAscending }
            case .trials:
                let a = grouped[left.id]?.count ?? 0
                let b = grouped[right.id]?.count ?? 0
                if a != b { return a > b }
            }
            return left.id < right.id
        }
    }

    static func outcome(for id: Int64, trials: [Trial]) -> String {
        let records = trials.filter { $0.candidateId == id }
        if records.contains(where: { $0.status == "accepted" }) { return "accepted" }
        return records.max(by: { $0.id < $1.id })?.status ?? "not_tried"
    }
}

struct StatusBadge: View {
    let status: String

    private var colour: Color {
        switch status {
        case "accepted", "ok", "measured", "complete": .green
        case "running", "queued", "starting": .blue
        case "error", "failed", "rejected": .red
        case "cancelled", "time_limit": .orange
        case let value where value.hasPrefix("skipped"): .orange
        default: .secondary
        }
    }

    private var icon: String {
        switch status {
        case "accepted", "ok", "measured", "complete": "checkmark.circle.fill"
        case "running", "queued", "starting": "clock.fill"
        case "error", "failed", "rejected": "exclamationmark.circle.fill"
        default: "minus.circle"
        }
    }

    var body: some View {
        Label(status.replacingOccurrences(of: "_", with: " ").capitalized, systemImage: icon)
            .font(.caption.weight(.medium))
            .foregroundStyle(colour)
            .padding(.horizontal, 8).padding(.vertical, 4)
            .background(colour.opacity(0.1), in: Capsule())
            .fixedSize()
    }
}

enum DisplayDate {
    static func date(_ value: String) -> Date? {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = formatter.date(from: value) ?? ISO8601DateFormatter().date(from: value) { return date }
        let database = DateFormatter()
        database.locale = Locale(identifier: "en_US_POSIX")
        database.calendar = Calendar(identifier: .gregorian)
        database.timeZone = TimeZone(secondsFromGMT: 0)
        database.dateFormat = "yyyy-MM-dd HH:mm:ss"
        return database.date(from: value)
    }

    static func text(_ value: String) -> String {
        date(value)?.formatted(date: .abbreviated, time: .shortened) ?? value
    }
}
