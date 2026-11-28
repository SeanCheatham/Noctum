import SwiftUI

enum BaselineResult: String, CaseIterable, Identifiable {
    case all = "All results", measured = "Measured", attention = "Needs review"
    var id: Self { self }
}

struct BaselineQuery {
    var search = ""
    var result = BaselineResult.all

    func apply(to baselines: [Baseline]) -> [Baseline] {
        let terms = search.split(whereSeparator: \.isWhitespace).map(String.init)
        return baselines.filter { baseline in
            let text = [baseline.harness, baseline.testName, baseline.status, baseline.reason ?? ""].joined(separator: " ")
            guard terms.allSatisfy({ text.localizedCaseInsensitiveContains($0) }) else { return false }
            switch result {
            case .all: return true
            case .measured: return baseline.status == "measured"
            case .attention: return baseline.status != "measured"
            }
        }
    }
}

struct BaselineGuidance {
    let title: String
    let action: String

    init?(_ baseline: Baseline) {
        switch baseline.status {
        case "measured": return nil
        case "skipped_small":
            title = "Below the instruction floor"
            action = "Use a larger fixed workload if this function needs optimization."
        case "skipped_nondet":
            title = "Counts are not repeatable"
            action = "Check fixed input, thread use, and guest system calls. Correct the cause before a new measurement."
        case "skipped_fail":
            title = "Guest measurement failed"
            action = "Check guest output and fence markers. The test must pass in a static Linux musl binary."
        case "skipped_env":
            title = "Workload is not eligible"
            action = "Use a fixed workload supported by the guest. Check the saved reason and workload settings."
        default:
            title = "Result needs review"
            action = "Check the saved reason and daemon output before a new run."
        }
    }
}

struct BaselinePanel: View {
    let baselines: [Baseline]
    @State var query = BaselineQuery()

    private var visible: [Baseline] { query.apply(to: baselines) }

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text("Latest baseline workloads").font(.headline)
                    Spacer()
                    Text("\(visible.count) of \(baselines.count)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                if baselines.isEmpty {
                    Text("No baseline results.").foregroundStyle(.secondary).padding(.vertical, 12)
                } else {
                    TextField("Search workloads or saved reasons", text: $query.search)
                        .textFieldStyle(.roundedBorder).accessibilityLabel("Search baseline workloads")
                    Picker("Workload result", selection: $query.result) {
                        ForEach(BaselineResult.allCases) { Text($0.rawValue).tag($0) }
                    }.pickerStyle(.segmented)
                    if visible.isEmpty {
                        VStack(spacing: 10) {
                            Text("No matching workloads").foregroundStyle(.secondary)
                            Button("Clear filters") { query = BaselineQuery() }
                        }.frame(maxWidth: .infinity).padding(.vertical, 16)
                    }
                    ForEach(visible) { baseline in
                        Divider()
                        VStack(alignment: .leading, spacing: 10) {
                            HStack(alignment: .top, spacing: 16) {
                                VStack(alignment: .leading, spacing: 5) {
                                    Text(baseline.testName).font(.system(.body, design: .monospaced)).textSelection(.enabled)
                                    Text(baseline.harness).font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                VStack(alignment: .trailing, spacing: 6) {
                                    StatusBadge(status: baseline.status)
                                    Text(baseline.insnCount.map { "\($0.formatted()) instructions" } ?? "No instruction count")
                                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                }
                            }
                            if let guidance = BaselineGuidance(baseline) {
                                VStack(alignment: .leading, spacing: 5) {
                                    Label(guidance.title, systemImage: "info.circle").font(.caption.weight(.medium))
                                    Text(guidance.action).font(.caption).foregroundStyle(.secondary)
                                }.textSelection(.enabled)
                            }
                            if let reason = baseline.reason, !reason.isEmpty {
                                DisclosureGroup("Saved reason") {
                                    Text(reason).font(.caption).textSelection(.enabled)
                                        .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 4)
                                }.font(.caption)
                            }
                        }
                    }
                }
            }.padding(12)
        }
    }
}
