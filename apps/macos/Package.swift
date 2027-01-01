// swift-tools-version: 5.10
import PackageDescription
import Foundation

let releaseDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
    .appendingPathComponent("../../target/release").standardizedFileURL.path

let hubSDK = ProcessInfo.processInfo.environment["NEURAL_HUB_SDK"]
let package = Package(
    name: "OVPStudio",
    platforms: [
        .macOS(.v14)
    ],
    products: [
        .executable(name: "OVPStudio", targets: ["OVPStudio"])
    ],
    targets: [
        .systemLibrary(
            name: "COvpEngine",
            path: "Sources/COvpEngine"
        ),
        .executableTarget(
            name: "OVPStudio",
            dependencies: ["COvpEngine"],
            path: "Sources/OVPStudio",
            swiftSettings: hubSDK.map { [.unsafeFlags(["-I", $0])] } ?? [],
            linkerSettings: (hubSDK.map { [.unsafeFlags(["-L", $0, "-lNeuralHub", "-lhub_client", "-framework", "Security"])] } ?? []) + [
                .unsafeFlags([
                    "-L" + releaseDir,
                    "-lovp_engine",
                    "-Xlinker", "-rpath", "-Xlinker", "@executable_path/../Frameworks",
                    "-Xlinker", "-rpath", "-Xlinker", releaseDir,
                    "-Xlinker", "-rpath", "-Xlinker", "/opt/homebrew/lib"
                ]),
                .linkedFramework("AppKit"),
                .linkedFramework("Metal"),
                .linkedFramework("QuartzCore"),
                .linkedFramework("Speech"),
                .linkedFramework("UniformTypeIdentifiers")
            ]
        )
    ]
)
