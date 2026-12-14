// swift-tools-version: 6.2
import PackageDescription

// fatfish.app's libraries. The app target itself is App/, built by project.yml.
// FatfishCore: value types, the `fatfish` wire codecs and synthetic data. Foundation only.
// FatfishAppKit: the child process, the hotkey, permissions, the front window and the menu bar.
// FatfishOnboard: `/onboard` capture: the record pipe, the screen, the pointer and the voice.
// Language mode 6 is strict concurrency `complete`; every warning is an error.
let strict: [SwiftSetting] = [.treatAllWarnings(as: .error)]

let package = Package(
    name: "FatfishApp",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "InterviewProtocol", targets: ["InterviewProtocol"]),
        .executable(name: "fatfish-interview", targets: ["FatfishInterview"]),
        .library(name: "FatfishCore", targets: ["FatfishCore"]),
        .library(name: "FatfishAppKit", targets: ["FatfishAppKit"]),
        .library(name: "FatfishOnboard", targets: ["FatfishOnboard"]),
    ],
    targets: [
        // The helper has no dependency on the journal, capture stack or app.
        .target(name: "InterviewProtocol", swiftSettings: strict),
        .executableTarget(name: "FatfishInterview", dependencies: ["InterviewProtocol"], path: "Interview", swiftSettings: strict),
        .testTarget(name: "FatfishInterviewTests", dependencies: ["FatfishInterview", "InterviewProtocol"], swiftSettings: strict),
        .target(name: "FatfishCore", dependencies: ["InterviewProtocol"], swiftSettings: strict),
        .target(name: "FatfishAppKit", dependencies: ["FatfishCore"], swiftSettings: strict),
        .target(name: "FatfishOnboard", dependencies: ["FatfishCore", "FatfishAppKit"], swiftSettings: strict),
        .testTarget(name: "FatfishCoreTests", dependencies: ["FatfishCore"], swiftSettings: strict),
        .testTarget(name: "FatfishAppKitTests", dependencies: ["FatfishAppKit"], swiftSettings: strict),
        .testTarget(name: "FatfishOnboardTests", dependencies: ["FatfishOnboard"], swiftSettings: strict),
    ],
    swiftLanguageModes: [.v6]
)
