import SwiftUI

struct CampaignLaunchSheet: View {
    let repository: Repository
    let start: (CampaignRunRequest) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var hours = 8
    @State private var minutes = 0
    @State private var untilStopped = false

    private var seconds: Int { (hours * 60 + minutes) * 60 }

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Run campaign").font(.title2.bold())
            Text(repository.name).foregroundStyle(.secondary)
            Picker("Run mode", selection: $untilStopped) {
                Text("For a duration").tag(false)
                Text("Until stopped").tag(true)
            }
            .pickerStyle(.segmented)

            HStack {
                Picker("Hours", selection: $hours) {
                    ForEach(0...24, id: \.self) { Text($0.formatted()) }
                }
                Picker("Minutes", selection: $minutes) {
                    ForEach(0..<60, id: \.self) { Text($0.formatted()) }
                }
            }
            .disabled(untilStopped)

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Start campaign") {
                    start(CampaignRunRequest(repositoryID: repository.id,
                                             durationSeconds: untilStopped ? nil : seconds,
                                             untilStopped: untilStopped))
                    dismiss()
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!untilStopped && seconds == 0)
            }
        }
        .padding(24)
        .frame(width: 380)
    }
}
