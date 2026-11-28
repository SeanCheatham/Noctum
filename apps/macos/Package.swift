// swift-tools-version: 6.4
import PackageDescription

let package = Package(
    name: "NoctumApp",
    platforms: [.macOS(.v26)],
    products: [.executable(name: "NoctumApp", targets: ["NoctumApp"])],
    targets: [
        .executableTarget(name: "NoctumApp"),
        .testTarget(name: "NoctumAppTests", dependencies: ["NoctumApp"])
    ]
)
