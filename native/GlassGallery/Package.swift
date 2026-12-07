// swift-tools-version: 6.2
import PackageDescription

// FatfishCore: the value types the native app is built from (FAT-32, FAT-33). Foundation only.
// CaptureSpike: the ScreenCaptureKit calls FAT-29 needs, compiled under Swift 6 (see SPIKE.md).
let package = Package(
    name: "FatfishCore",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "FatfishCore", targets: ["FatfishCore"]),
        .library(name: "CaptureSpike", targets: ["CaptureSpike"]),
    ],
    targets: [
        .target(name: "FatfishCore"),
        .target(name: "CaptureSpike"),
        .testTarget(name: "FatfishCoreTests", dependencies: ["FatfishCore"]),
    ],
    swiftLanguageModes: [.v6]
)
