// swift-tools-version: 6.2
import PackageDescription

// fatfish.app's libraries (FAT-32). The app target itself is App/, built by project.yml.
// FatfishCore: value types, the `fatfish` wire codecs and synthetic data. Foundation only.
// FatfishAppKit: the child process, the hotkey, permissions, the front window and the menu bar.
// Language mode 6 is strict concurrency `complete`; every warning is an error.
let strict: [SwiftSetting] = [.treatAllWarnings(as: .error)]

let package = Package(
    name: "FatfishApp",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "FatfishCore", targets: ["FatfishCore"]),
        .library(name: "FatfishAppKit", targets: ["FatfishAppKit"]),
    ],
    targets: [
        .target(name: "FatfishCore", swiftSettings: strict),
        .target(name: "FatfishAppKit", dependencies: ["FatfishCore"], swiftSettings: strict),
        .testTarget(name: "FatfishCoreTests", dependencies: ["FatfishCore"], swiftSettings: strict),
        .testTarget(name: "FatfishAppKitTests", dependencies: ["FatfishAppKit"], swiftSettings: strict),
    ],
    swiftLanguageModes: [.v6]
)
