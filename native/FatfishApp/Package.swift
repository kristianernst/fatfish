// swift-tools-version: 6.2
import PackageDescription

// fatfish.app's libraries (FAT-32). The app target itself is App/, built by project.yml.
// FatfishCore: value types, the `fatfish` wire codecs and synthetic data. Foundation only.
// FatfishAppKit: the child process, the hotkey, permissions, the front window and the menu bar.
// FatfishOnboard: `/onboard` capture (FAT-33): the record pipe, the screen, the pointer and the voice.
// Language mode 6 is strict concurrency `complete`; every warning is an error.
let strict: [SwiftSetting] = [.treatAllWarnings(as: .error)]

let package = Package(
    name: "FatfishApp",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "FatfishCore", targets: ["FatfishCore"]),
        .library(name: "FatfishAppKit", targets: ["FatfishAppKit"]),
        .library(name: "FatfishOnboard", targets: ["FatfishOnboard"]),
    ],
    targets: [
        .target(name: "FatfishCore", swiftSettings: strict),
        .target(name: "FatfishAppKit", dependencies: ["FatfishCore"], swiftSettings: strict),
        .target(name: "FatfishOnboard", dependencies: ["FatfishCore", "FatfishAppKit"], swiftSettings: strict),
        .testTarget(name: "FatfishCoreTests", dependencies: ["FatfishCore"], swiftSettings: strict),
        .testTarget(name: "FatfishAppKitTests", dependencies: ["FatfishAppKit"], swiftSettings: strict),
        .testTarget(name: "FatfishOnboardTests", dependencies: ["FatfishOnboard"], swiftSettings: strict),
    ],
    swiftLanguageModes: [.v6]
)
