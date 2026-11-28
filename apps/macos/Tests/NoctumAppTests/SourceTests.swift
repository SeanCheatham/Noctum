import Foundation
import AppKit
import SwiftUI
import Testing
@testable import NoctumApp

@MainActor
struct SourceTests {
    @Test func sourceFindBarKeepsTextReadOnlyAndPreservesHeat() async throws {
        let source = "// 🦀\nfn café() {\n    work();\n}\n"
        let view = SourceView(source: source, firstLine: 2, lastLine: 4, share: 0.5)
        let host = NSHostingView(rootView: view)
        host.frame = NSRect(x: 0, y: 0, width: 700, height: 400)
        let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        host.rootView = SourceView(source: source, firstLine: 2, lastLine: 4, share: 0.5, findRequest: 1)
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(50))
        func findText(_ view: NSView) -> NSTextView? {
            if let text = view as? NSTextView, text.string == source { return text }
            return view.subviews.lazy.compactMap(findText).first
        }
        let text = try #require(findText(host))
        let scroll = try #require(text.enclosingScrollView)
        #expect(text.usesFindBar)
        #expect(scroll.isFindBarVisible)
        #expect(!text.isEditable)
        #expect(text.string == source)
        let range = SourceView.functionRange(source: source, firstLine: 2, lastLine: 4)
        #expect(text.textStorage?.attribute(.backgroundColor, at: range.location, effectiveRange: nil) != nil)
        if let directory = ProcessInfo.processInfo.environment["NOCTUM_GUI_RENDER_DIR"] {
            window.orderFrontRegardless()
            try await Task.sleep(for: .milliseconds(150))
            let capture = Process()
            capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
            capture.arguments = ["-x", "-l", String(window.windowNumber),
                                 URL(fileURLWithPath: directory).appendingPathComponent("source-find.png").path]
            try capture.run()
            capture.waitUntilExit()
            #expect(capture.terminationStatus == 0)
            window.orderOut(nil)
        }
    }

    @Test func sourceViewKeepsTextInsideTheVisibleArea() throws {
        let source = "pub fn example() {\n    let value = 42;\n    assert_eq!(value, 42);\n}\n"
        let host = NSHostingView(rootView: VStack(spacing: 0) {
            Text("Source file").frame(height: 40)
            SourceView(source: source, firstLine: 0, lastLine: 0, share: 0)
        }.frame(width: 700, height: 400))
        host.frame = NSRect(x: 0, y: 0, width: 700, height: 400)
        let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        window.display()
        func findText(_ view: NSView) -> NSTextView? {
            if let text = view as? NSTextView { return text }
            return view.subviews.lazy.compactMap(findText).first
        }
        let text = try #require(findText(host))
        let scroll = try #require(text.enclosingScrollView)
        #expect(text.string == source)
        #expect(scroll.frame.width <= 700)
        #expect(scroll.frame.height <= 400)
        let layout = try #require(text.layoutManager)
        #expect(layout.usedRect(for: try #require(text.textContainer)).width > 0)
        let glyph = layout.boundingRect(forGlyphRange: NSRange(location: 0, length: 3), in: try #require(text.textContainer))
        #expect(glyph.minX.isFinite && glyph.minY.isFinite)
        #expect(glyph.maxX < 700)
        #expect(text.visibleRect.intersects(glyph.offsetBy(dx: text.textContainerInset.width, dy: text.textContainerInset.height)))
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let scale = CGFloat(bitmap.pixelsWide) / host.bounds.width
        var colouredPixels = 0
        for y in Int(40 * scale)..<Int(180 * scale) {
            for x in Int(75 * scale)..<Int(400 * scale) {
                guard let colour = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB) else { continue }
                let channels = [colour.redComponent, colour.greenComponent, colour.blueComponent]
                if channels.max()! - channels.min()! > 0.2 { colouredPixels += 1 }
            }
        }
        #expect(colouredPixels > 20, "The ruler must not cover source text.")
        if let path = ProcessInfo.processInfo.environment["NOCTUM_RENDER_TEST_PATH"] {
            try bitmap.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: path))
        }
    }

    @Test func fileTreeKeepsFoldersAndFilePaths() {
        let tree = FileNode.tree(paths: ["README.md", "src/entity.rs", "src/parser/mod.rs", "src/parser/a file.rs"])
        #expect(tree.map(\.name) == ["src", "README.md"])
        #expect(tree[0].children?.map(\.id) == ["src/parser", "src/entity.rs"])
        #expect(tree[0].children?.first?.children?.map(\.id) == ["src/parser/a file.rs", "src/parser/mod.rs"])
        #expect(FileNode.tree(paths: []).isEmpty)
    }

    @Test func heatIndicatorsIncludeOnlyTheFileAndItsParentDirectories() {
        let candidates = [
            Candidate(id: 1, symbol: "a", file: "src/parser/a.rs", lineStart: 1, lineEnd: 2, exclusiveCount: 100, share: 0.1, harness: "h", testName: "t"),
            Candidate(id: 2, symbol: "b", file: "src/parser/b.rs", lineStart: 1, lineEnd: 2, exclusiveCount: 200, share: 0.2, harness: "h", testName: "t"),
            Candidate(id: 3, symbol: "c", file: "src/cold.rs", lineStart: 1, lineEnd: 2, exclusiveCount: 0, share: 0, harness: "h", testName: "t")
        ]
        let heat = FileHeat(candidates: candidates)
        #expect(heat.count(at: "src") == 2)
        #expect(heat.count(at: "src/parser") == 2)
        #expect(heat.count(at: "src/parser/a.rs") == 1)
        #expect(heat.count(at: "src/cold.rs") == 0)
        #expect(heat.count(at: "src/parse") == 0)
        #expect(FileHeat(candidates: []).count(at: "src") == 0)
    }

    @Test func sourceRangesUseUTF16Offsets() {
        let source = "// 🦀\nfn hot() {\n    café();\n}\nfn cold() {}\n"
        let range = SourceView.functionRange(source: source, firstLine: 2, lastLine: 4)
        #expect((source as NSString).substring(with: range) == "fn hot() {\n    café();\n}\n")
        #expect(SourceView.functionRange(source: source, firstLine: 90, lastLine: 95).length == 0)
        #expect(SourceView.functionRange(source: source, firstLine: 0, lastLine: 4).length == 0)
        #expect(SourceView.functionRange(source: source, firstLine: 4, lastLine: 2).length == 0)
    }

    @Test func sourceRangesKeepTheLastLine() {
        let source = "fn hot() {\r\n    work();\r\n}"
        #expect((source as NSString).substring(with: SourceView.functionRange(source: source, firstLine: 2, lastLine: 3)) == "    work();\r\n}")
    }

    @Test func connectionAcceptsOnlyLocalHTTP() throws {
        for address in ["http://127.0.0.1:8420", "http://localhost:8420/", "http://[::1]:8420"] {
            _ = try NoctumAPI(address: address)
        }
        for address in ["https://localhost", "http://example.com", "file:///tmp/a", "http://localhost/api", "http://user@localhost", "http://localhost?x=1"] {
            #expect(throws: APIError.self) { try NoctumAPI(address: address) }
        }
    }

    @Test func reportDecodesTheDaemonContract() throws {
        let data = Data(#"{"campaign":{"status":"time_limit","started_at":"today","base_commit":"base","summary":{"accepted_changes":1,"accepted_workloads":3,"model_trials":6,"workload_attempts":9}},"run":{"id":1,"git_sha":"abc","target":"aarch64-unknown-linux-musl","measurement_profile":"ram-insn-v2","started_at":"today","status":"ok"},"baselines":[],"candidates":[{"id":2,"symbol":"hot","file":"src/lib.rs","line_start":1,"line_end":3,"exclusive_count":700,"share":0.7,"harness":"h","test_name":"work"}],"trials":[{"id":3,"candidate_id":2,"status":"accepted","host_check_passed":true,"stdout_matched":true,"baseline_count":1000,"insn_count":800}],"commits":{"3":"def"}}"#.utf8)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let report = try decoder.decode(CampaignReport.self, from: data)
        #expect(report.campaign?.summary.acceptedChanges == 1)
        #expect(report.campaign?.summary.acceptedWorkloads == 3)
        #expect(report.run?.gitSha == "abc")
        #expect(report.trials[0].candidateId == report.candidates[0].id)
        #expect(report.trials[0].hostCheckPassed)
        #expect(report.commits["3"] == "def")
    }
}
