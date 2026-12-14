import AppKit
import Darwin
import FatfishCore
import Foundation
import QuartzCore
import SwiftUI

/// `--synthetic --bench-onboard`: reproducible synthetic benchmark for the native Mac `/onboard`
/// experience. Measures warm in-app opening latency, offscreen 2x SwiftUI rasterization, and real
/// process memory (`phys_footprint` / RSS) and CPU across menu-bar idle, timeline idle, `/onboard`
/// ready idle, `/onboard` review idle, and post-window-teardown idle states.
///
/// Strictly synthetic: refuses to run unless `LaunchOptions.current.synthetic` is true. Never
/// touches live user data, Keychain, permissions, host capture, or external processes. Never
/// orders windows on screen. Aspirational targets are reported for context only and never gate
/// the exit code.
@MainActor
enum OnboardBenchmark {
    private static let schemaVersion = "fatfish.bench.onboard.app.v1"
    private static let bytesPerMiB = 1_048_576.0

    private enum OutputFormat: String {
        case text
        case json
    }

    private struct ParseError: Error {
        let message: String
    }

    private struct Config {
        let warmup: Int
        let samples: Int
        let idleMs: Int
        let renderSamples: Int
        let jsonOutputPath: String?
        let format: OutputFormat

        static func parse(arguments: [String], environment: [String: String]) -> Result<Config, ParseError> {
            func argValue(_ flag: String) -> String? {
                guard let idx = arguments.firstIndex(of: flag), idx + 1 < arguments.count else { return nil }
                return arguments[idx + 1]
            }

            func parseInt(flag: String, envKey: String, defaultValue: Int, range: ClosedRange<Int>) -> Result<Int, ParseError> {
                guard let raw = argValue(flag) ?? environment[envKey], !raw.isEmpty else {
                    return .success(defaultValue)
                }
                guard let parsed = Int(raw), range.contains(parsed) else {
                    return .failure(ParseError(message: "\(flag) / \(envKey) must be an integer in \(range.lowerBound)...\(range.upperBound) (got '\(raw)')"))
                }
                return .success(parsed)
            }

            let warmup: Int
            switch parseInt(flag: "--bench-warmup", envKey: "FATFISH_BENCH_WARMUP", defaultValue: 3, range: 0...50) {
            case .success(let v): warmup = v
            case .failure(let e): return .failure(e)
            }

            let samples: Int
            switch parseInt(flag: "--bench-samples", envKey: "FATFISH_BENCH_SAMPLES", defaultValue: 15, range: 1...200) {
            case .success(let v): samples = v
            case .failure(let e): return .failure(e)
            }

            let idleMs: Int
            switch parseInt(flag: "--bench-idle-ms", envKey: "FATFISH_BENCH_IDLE_MS", defaultValue: 2000, range: 200...30_000) {
            case .success(let v): idleMs = v
            case .failure(let e): return .failure(e)
            }

            let renderSamples: Int
            switch parseInt(flag: "--bench-render-samples", envKey: "FATFISH_BENCH_RENDER_SAMPLES", defaultValue: 5, range: 1...50) {
            case .success(let v): renderSamples = v
            case .failure(let e): return .failure(e)
            }

            let jsonOutputPath = argValue("--bench-json") ?? environment["FATFISH_BENCH_JSON"].flatMap { $0.isEmpty ? nil : $0 }

            let rawFormat = (argValue("--bench-format") ?? environment["FATFISH_BENCH_FORMAT"] ?? "text").lowercased()
            guard let format = OutputFormat(rawValue: rawFormat) else {
                return .failure(ParseError(message: "--bench-format / FATFISH_BENCH_FORMAT must be 'text' or 'json' (got '\(rawFormat)')"))
            }

            return .success(Config(
                warmup: warmup,
                samples: samples,
                idleMs: idleMs,
                renderSamples: renderSamples,
                jsonOutputPath: jsonOutputPath,
                format: format
            ))
        }
    }

    private struct MemorySnapshot: Encodable {
        let physFootprintBytes: UInt64
        let physFootprintMB: Double
        let rssBytes: UInt64
        let rssMB: Double
        let peakRssBytes: UInt64
        let peakRssMB: Double

        enum CodingKeys: String, CodingKey {
            case physFootprintBytes = "phys_footprint_bytes"
            case physFootprintMB = "phys_footprint_mb"
            case rssBytes = "rss_bytes"
            case rssMB = "rss_mb"
            case peakRssBytes = "peak_rss_bytes"
            case peakRssMB = "peak_rss_mb"
        }
    }

    private struct CPUSample {
        let userMs: Double
        let sysMs: Double
        var totalMs: Double { userMs + sysMs }
    }

    private struct LatencyStats: Encodable {
        let samples: Int
        let minMs: Double
        let p50Ms: Double
        let p95Ms: Double
        let maxMs: Double
        let meanMs: Double

        enum CodingKeys: String, CodingKey {
            case samples
            case minMs = "min_ms"
            case p50Ms = "p50_ms"
            case p95Ms = "p95_ms"
            case maxMs = "max_ms"
            case meanMs = "mean_ms"
        }

        static func summarize(_ values: [Double]) -> LatencyStats {
            guard !values.isEmpty else {
                return LatencyStats(samples: 0, minMs: 0, p50Ms: 0, p95Ms: 0, maxMs: 0, meanMs: 0)
            }
            let sorted = values.sorted()
            let mean = sorted.reduce(0, +) / Double(sorted.count)
            return LatencyStats(
                samples: sorted.count,
                minMs: round3(sorted[0]),
                p50Ms: round3(percentile(sorted, pct: 50)),
                p95Ms: round3(percentile(sorted, pct: 95)),
                maxMs: round3(sorted[sorted.count - 1]),
                meanMs: round3(mean)
            )
        }

        private static func percentile(_ sorted: [Double], pct: Int) -> Double {
            let idx = max(0, min(sorted.count - 1, ((pct * sorted.count + 99) / 100) - 1))
            return sorted[idx]
        }
    }

    private struct IdlePhaseReport: Encodable {
        let phase: String
        let description: String
        let wallMs: Double
        let cpuUserMs: Double
        let cpuSysMs: Double
        let cpuTotalMs: Double
        let cpuPercentSingleCore: Double
        let memoryStart: MemorySnapshot
        let memoryEnd: MemorySnapshot
        let physFootprintDeltaMB: Double
        let physFootprintDeltaVsTimelineMB: Double?

        enum CodingKeys: String, CodingKey {
            case phase
            case description
            case wallMs = "wall_ms"
            case cpuUserMs = "cpu_user_ms"
            case cpuSysMs = "cpu_sys_ms"
            case cpuTotalMs = "cpu_total_ms"
            case cpuPercentSingleCore = "cpu_percent_single_core"
            case memoryStart = "memory_start"
            case memoryEnd = "memory_end"
            case physFootprintDeltaMB = "phys_footprint_delta_mb"
            case physFootprintDeltaVsTimelineMB = "phys_footprint_delta_vs_timeline_mb"
        }
    }

    private struct AspirationalTarget: Encodable {
        let metric: String
        let target: String
        let measured: String
        let status: String
        let aspirational: Bool
        let gating: Bool
    }

    private struct HostMetadata: Encodable {
        let osVersion: String
        let arch: String
        let logicalCPUs: Int
        let physicalMemoryGB: Double
        let appVersion: String
        let buildConfiguration: String
        let syntheticMode: Bool

        enum CodingKeys: String, CodingKey {
            case osVersion = "os_version"
            case arch
            case logicalCPUs = "logical_cpus"
            case physicalMemoryGB = "physical_memory_gb"
            case appVersion = "app_version"
            case buildConfiguration = "build_configuration"
            case syntheticMode = "synthetic_mode"
        }
    }

    private struct StartupReport: Encodable {
        let launchToEntryMs: Double?
        let syntheticModelRefreshMs: Double
        let timelineWindowCreateAndLayoutMs: Double

        enum CodingKeys: String, CodingKey {
            case launchToEntryMs = "launch_to_entry_ms"
            case syntheticModelRefreshMs = "synthetic_model_refresh_ms"
            case timelineWindowCreateAndLayoutMs = "timeline_window_create_and_layout_ms"
        }
    }

    private struct OnboardOpenReport: Encodable {
        let warmupIterations: Int
        let measuredSamples: Int
        let firstOpenToLayoutMs: Double
        let firstOpenToSessionReadyMs: Double
        let warmOpenToLayout: LatencyStats
        let warmOpenToSessionReady: LatencyStats
        let warmCloseToTimeline: LatencyStats
        let openCloseCyclesPhysFootprintDeltaMB: Double
        let walkthroughShareSynthetic: LatencyStats
        let stopAndReviewSynthetic: LatencyStats
        let syntheticReviewSteps: Int
        let syntheticBriefBytes: Int
        let firstRender2xMs: Double
        let warmRender2x: LatencyStats
        let renderedPixelSize: String

        enum CodingKeys: String, CodingKey {
            case warmupIterations = "warmup_iterations"
            case measuredSamples = "measured_samples"
            case firstOpenToLayoutMs = "first_open_to_layout_ms"
            case firstOpenToSessionReadyMs = "first_open_to_session_ready_ms"
            case warmOpenToLayout = "warm_open_to_layout"
            case warmOpenToSessionReady = "warm_open_to_session_ready"
            case warmCloseToTimeline = "warm_close_to_timeline"
            case openCloseCyclesPhysFootprintDeltaMB = "open_close_cycles_phys_footprint_delta_mb"
            case walkthroughShareSynthetic = "walkthrough_share_synthetic"
            case stopAndReviewSynthetic = "stop_and_review_synthetic"
            case syntheticReviewSteps = "synthetic_review_steps"
            case syntheticBriefBytes = "synthetic_brief_bytes"
            case firstRender2xMs = "first_render_2x_ms"
            case warmRender2x = "warm_render_2x"
            case renderedPixelSize = "rendered_pixel_size"
        }
    }

    private struct BenchmarkReport: Encodable {
        let schema: String
        let host: HostMetadata
        let startup: StartupReport
        let onboardOpen: OnboardOpenReport
        let idlePhases: [IdlePhaseReport]
        let aspirationalTargets: [AspirationalTarget]
        let measuredScope: [String]
        let notCovered: [String]

        enum CodingKeys: String, CodingKey {
            case schema
            case host
            case startup
            case onboardOpen = "onboard_open"
            case idlePhases = "idle_phases"
            case aspirationalTargets = "aspirational_targets"
            case measuredScope = "measured_scope"
            case notCovered = "not_covered"
        }
    }

    /// Entrypoint invoked by `FatfishApp.swift` when `--bench-onboard` is passed.
    static func run() async -> Int32 {
        let launchToEntryMs = processStartElapsedMs()

        // Fail closed unless the process was launched strictly in synthetic mode so AppDelegate
        // never touched PermissionProbe, UserDefaults, FatfishTransport, or host data.
        guard LaunchOptions.current.synthetic else {
            writeStderr("bench-onboard: refusing to run without synthetic mode (--synthetic or FATFISH_SYNTHETIC=1)\n")
            return 2
        }

        let config: Config
        switch Config.parse(arguments: CommandLine.arguments, environment: ProcessInfo.processInfo.environment) {
        case .success(let parsed):
            config = parsed
        case .failure(let error):
            writeStderr("bench-onboard: invalid arguments: \(error.message)\n")
            return 64
        }

        let clock = ContinuousClock()
        let syntheticOptions = LaunchOptions(arguments: ["--synthetic"], environment: ["FATFISH_SYNTHETIC": "1"])
        let model = AppModel(options: syntheticOptions)
        guard model.isSynthetic, model.onboard.isSynthetic else {
            writeStderr("bench-onboard: synthetic mode verification failed\n")
            return 2
        }
        defer {
            model.closeOnboard()
            model.shutdown()
        }

        // Load synthetic timeline fixtures and start the synthetic status loop (no feeders, no permissions).
        let refreshStart = clock.now
        await model.refresh()
        let syntheticModelRefreshMs = milliseconds(refreshStart.duration(to: clock.now))
        guard !model.moments.isEmpty else {
            writeStderr("bench-onboard: synthetic timeline loaded zero moments\n")
            return 1
        }
        model.start()

        // Phase 1: Menu-bar idle (no NSWindow materialized, no /onboard open).
        try? await Task.sleep(for: .milliseconds(100))
        let idleMenuBar = await measureIdlePhase(
            phase: "idle_menu_bar",
            description: "Synthetic AppModel started; no NSWindow materialized and /onboard closed",
            idleMs: config.idleMs,
            baselineTimelineFootprintBytes: nil,
            clock: clock
        )

        // Phase 2: Construct the real production Timeline NSWindow (stays offscreen under .prohibited).
        let winStart = clock.now
        let (window, sizingOptions) = makeTimelineWindow(model: model)
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        let timelineWindowCreateMs = milliseconds(winStart.duration(to: clock.now))
        var windowClosed = false
        defer {
            if !windowClosed {
                window.contentViewController = nil
                window.close()
            }
        }

        guard sizingOptions.isEmpty else {
            writeStderr("bench-onboard: expected NSHostingController.sizingOptions == []\n")
            return 1
        }
        let contentSize = window.contentView?.bounds.size ?? .zero
        guard Int(contentSize.width.rounded()) == Int(Metric.window.width),
            Int(contentSize.height.rounded()) == Int(Metric.window.height)
        else {
            writeStderr("bench-onboard: unexpected NSWindow content size \(contentSize) != \(Metric.window)\n")
            return 1
        }

        // Let TimelineWindowView's initial `.task(id:)` settle before taking the timeline idle baseline.
        try? await Task.sleep(for: .milliseconds(150))
        window.layoutIfNeeded()
        CATransaction.flush()

        let idleTimeline = await measureIdlePhase(
            phase: "idle_timeline_window",
            description: "Warm offscreen Timeline NSWindow (1080x720) with /onboard closed",
            idleMs: config.idleMs,
            baselineTimelineFootprintBytes: nil,
            clock: clock
        )
        let timelineBaselineFootprint = idleTimeline.memoryEnd.physFootprintBytes

        // Phase 3: Warm in-app /onboard open latency (first open + warmup + N measured warm cycles).
        guard let firstOpen = await measureOpenOnboardOnce(model: model, window: window, clock: clock) else {
            writeStderr("bench-onboard: first /onboard open failed synthetic invariant\n")
            return 1
        }
        guard await measureCloseOnboardOnce(model: model, window: window, clock: clock) != nil else {
            writeStderr("bench-onboard: first /onboard close failed synthetic invariant\n")
            return 1
        }

        for _ in 0..<config.warmup {
            guard await measureOpenOnboardOnce(model: model, window: window, clock: clock) != nil,
                await measureCloseOnboardOnce(model: model, window: window, clock: clock) != nil
            else {
                writeStderr("bench-onboard: warmup /onboard open/close failed synthetic invariant\n")
                return 1
            }
        }

        let preCycleMem = sampleMemory()
        var openToLayoutSamples: [Double] = []
        var openToReadySamples: [Double] = []
        var closeToTimelineSamples: [Double] = []
        openToLayoutSamples.reserveCapacity(config.samples)
        openToReadySamples.reserveCapacity(config.samples)
        closeToTimelineSamples.reserveCapacity(config.samples)

        for _ in 0..<config.samples {
            guard let opened = await measureOpenOnboardOnce(model: model, window: window, clock: clock),
                let closedMs = await measureCloseOnboardOnce(model: model, window: window, clock: clock)
            else {
                writeStderr("bench-onboard: measured /onboard open/close cycle failed synthetic invariant\n")
                return 1
            }
            openToLayoutSamples.append(opened.toLayoutMs)
            openToReadySamples.append(opened.toSessionReadyMs)
            closeToTimelineSamples.append(closedMs)
        }
        let postCycleMem = sampleMemory()
        let openCloseDeltaMB = round3(
            Double(Int64(bitPattern: postCycleMem.physFootprintBytes) &- Int64(bitPattern: preCycleMem.physFootprintBytes))
                / bytesPerMiB
        )

        // Phase 4: Idle while /onboard is open in ready (waiting) state.
        guard await measureOpenOnboardOnce(model: model, window: window, clock: clock) != nil else {
            writeStderr("bench-onboard: failed to open /onboard for idle ready phase\n")
            return 1
        }
        guard model.onboard.flow.capture == .waiting, !model.onboard.flow.showsHUD else {
            writeStderr("bench-onboard: expected /onboard ready phase in .waiting state without HUD\n")
            return 1
        }
        try? await Task.sleep(for: .milliseconds(100))
        let idleOnboardReady = await measureIdlePhase(
            phase: "idle_onboard_ready",
            description: "Warm offscreen NSWindow showing /onboard in ready/waiting state (still orb, no capture)",
            idleMs: config.idleMs,
            baselineTimelineFootprintBytes: timelineBaselineFootprint,
            clock: clock
        )

        // Phase 5: Synthetic walkthrough share & stop-to-review transitions + idle in review state.
        let transitionSamples = min(config.samples, 10)
        // Warmup transition (reuse the already-open ready session).
        guard await measureWalkthroughTransition(model: model, window: window, clock: clock) != nil else {
            writeStderr("bench-onboard: warmup synthetic walkthrough transition failed\n")
            return 1
        }
        guard await measureCloseOnboardOnce(model: model, window: window, clock: clock) != nil else {
            writeStderr("bench-onboard: failed to close after warmup walkthrough transition\n")
            return 1
        }

        var shareSamples: [Double] = []
        var reviewSamples: [Double] = []
        shareSamples.reserveCapacity(transitionSamples)
        reviewSamples.reserveCapacity(transitionSamples)

        for idx in 0..<transitionSamples {
            guard await measureOpenOnboardOnce(model: model, window: window, clock: clock) != nil,
                let timing = await measureWalkthroughTransition(model: model, window: window, clock: clock)
            else {
                writeStderr("bench-onboard: measured synthetic walkthrough transition \(idx + 1) failed\n")
                return 1
            }
            shareSamples.append(timing.shareMs)
            reviewSamples.append(timing.stopAndReviewMs)
            if idx + 1 < transitionSamples {
                guard await measureCloseOnboardOnce(model: model, window: window, clock: clock) != nil else {
                    writeStderr("bench-onboard: failed to close after walkthrough transition \(idx + 1)\n")
                    return 1
                }
            }
        }

        let syntheticReviewSteps = model.onboard.review?.steps.count ?? 0
        let syntheticBriefBytes = model.onboard.handoffMarkdown.utf8.count
        guard syntheticReviewSteps > 0, syntheticBriefBytes > 0 else {
            writeStderr("bench-onboard: synthetic review produced empty steps (\(syntheticReviewSteps)) or brief (\(syntheticBriefBytes)B)\n")
            return 1
        }

        try? await Task.sleep(for: .milliseconds(100))
        let idleOnboardReview = await measureIdlePhase(
            phase: "idle_onboard_review",
            description: "Warm offscreen NSWindow showing /onboard review (WalkthroughStepsView + TaskBrief, synthetic 3s poll loop active)",
            idleMs: config.idleMs,
            baselineTimelineFootprintBytes: timelineBaselineFootprint,
            clock: clock
        )

        // Phase 6: Close /onboard and tear down NSWindow (matching TimelineWindowController.windowWillClose).
        model.closeOnboard()
        await Task.yield()
        window.contentViewController = nil
        window.close()
        windowClosed = true
        CATransaction.flush()

        try? await Task.sleep(for: .milliseconds(150))
        let idleAfterClose = await measureIdlePhase(
            phase: "idle_after_window_close",
            description: "Post-teardown menu-bar idle after closing /onboard and releasing Timeline NSWindow",
            idleMs: config.idleMs,
            baselineTimelineFootprintBytes: timelineBaselineFootprint,
            clock: clock
        )

        // Phase 7: Offscreen 2x SwiftUI full-surface rasterization via ImageRenderer (OnboardInAppPlate).
        let stage = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1, height: 1),
            styleMask: .borderless,
            backing: .buffered,
            defer: false
        )
        stage.isReleasedWhenClosed = false
        stage.contentView = NSHostingView(rootView: Text(""))
        defer { stage.close() }

        await model.explainTask()
        _ = await model.onboard.starting?.value
        await model.onboard.shareFrontWindow()
        guard model.onboard.flow.isCaptureActive else {
            writeStderr("bench-onboard: failed to prepare synthetic state for 2x ImageRenderer pass\n")
            return 1
        }

        let expectedPixelW = Int(Metric.window.width * 2)
        let expectedPixelH = Int(Metric.window.height * 2)

        guard let firstRender2xMs = renderOnboardPlate2x(
            model: model,
            expectedWidth: expectedPixelW,
            expectedHeight: expectedPixelH,
            clock: clock
        ) else {
            writeStderr("bench-onboard: first 2x ImageRenderer pass of OnboardInAppPlate failed\n")
            return 1
        }

        var warmRenderSamples: [Double] = []
        warmRenderSamples.reserveCapacity(config.renderSamples)
        for _ in 0..<config.renderSamples {
            guard let ms = renderOnboardPlate2x(
                model: model,
                expectedWidth: expectedPixelW,
                expectedHeight: expectedPixelH,
                clock: clock
            ) else {
                writeStderr("bench-onboard: warm 2x ImageRenderer pass failed\n")
                return 1
            }
            warmRenderSamples.append(ms)
        }

        model.closeOnboard()

        let warmOpenLayoutStats = LatencyStats.summarize(openToLayoutSamples)
        let warmOpenReadyStats = LatencyStats.summarize(openToReadySamples)
        let warmCloseStats = LatencyStats.summarize(closeToTimelineSamples)
        let shareStats = LatencyStats.summarize(shareSamples)
        let reviewStats = LatencyStats.summarize(reviewSamples)
        let renderStats = LatencyStats.summarize(warmRenderSamples)

        let host = HostMetadata(
            osVersion: ProcessInfo.processInfo.operatingSystemVersionString,
            arch: currentArch(),
            logicalCPUs: ProcessInfo.processInfo.activeProcessorCount,
            physicalMemoryGB: round2(Double(ProcessInfo.processInfo.physicalMemory) / 1_073_741_824.0),
            appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0",
            buildConfiguration: currentBuildConfiguration(),
            syntheticMode: true
        )

        let startup = StartupReport(
            launchToEntryMs: launchToEntryMs.map(round3),
            syntheticModelRefreshMs: round3(syntheticModelRefreshMs),
            timelineWindowCreateAndLayoutMs: round3(timelineWindowCreateMs)
        )

        let openReport = OnboardOpenReport(
            warmupIterations: config.warmup,
            measuredSamples: config.samples,
            firstOpenToLayoutMs: round3(firstOpen.toLayoutMs),
            firstOpenToSessionReadyMs: round3(firstOpen.toSessionReadyMs),
            warmOpenToLayout: warmOpenLayoutStats,
            warmOpenToSessionReady: warmOpenReadyStats,
            warmCloseToTimeline: warmCloseStats,
            openCloseCyclesPhysFootprintDeltaMB: openCloseDeltaMB,
            walkthroughShareSynthetic: shareStats,
            stopAndReviewSynthetic: reviewStats,
            syntheticReviewSteps: syntheticReviewSteps,
            syntheticBriefBytes: syntheticBriefBytes,
            firstRender2xMs: round3(firstRender2xMs),
            warmRender2x: renderStats,
            renderedPixelSize: "\(expectedPixelW)x\(expectedPixelH)"
        )

        let idlePhases = [idleMenuBar, idleTimeline, idleOnboardReady, idleOnboardReview, idleAfterClose]

        let targets: [AspirationalTarget] = [
            AspirationalTarget(
                metric: "warm_open_to_layout_p95",
                target: "< 100 ms",
                measured: String(format: "%.2f ms", warmOpenLayoutStats.p95Ms),
                status: warmOpenLayoutStats.p95Ms < 100.0 ? "within_aspirational_target" : "above_aspirational_target",
                aspirational: true,
                gating: false
            ),
            AspirationalTarget(
                metric: "warm_open_to_session_ready_synthetic_p95",
                target: "< 250 ms",
                measured: String(format: "%.2f ms", warmOpenReadyStats.p95Ms),
                status: warmOpenReadyStats.p95Ms < 250.0 ? "within_aspirational_target" : "above_aspirational_target",
                aspirational: true,
                gating: false
            ),
            AspirationalTarget(
                metric: "idle_menu_bar_cpu",
                target: "< 0.5% single-core",
                measured: String(format: "%.2f%%", idleMenuBar.cpuPercentSingleCore),
                status: idleMenuBar.cpuPercentSingleCore < 0.5 ? "within_aspirational_target" : "above_aspirational_target",
                aspirational: true,
                gating: false
            ),
            AspirationalTarget(
                metric: "idle_onboard_ready_cpu",
                target: "< 0.5% single-core",
                measured: String(format: "%.2f%%", idleOnboardReady.cpuPercentSingleCore),
                status: idleOnboardReady.cpuPercentSingleCore < 0.5 ? "within_aspirational_target" : "above_aspirational_target",
                aspirational: true,
                gating: false
            ),
            AspirationalTarget(
                metric: "highest_idle_phys_footprint",
                target: "< 100 MiB across all phases",
                measured: String(format: "%.2f MiB", idlePhases.map(\.memoryEnd.physFootprintMB).max() ?? 0),
                status: idlePhases.allSatisfy { $0.memoryEnd.physFootprintMB > 0 && $0.memoryEnd.physFootprintMB < 100 }
                    ? "within_aspirational_target" : "above_aspirational_target",
                aspirational: true,
                gating: false
            ),
            AspirationalTarget(
                metric: "open_close_cycles_phys_footprint_delta",
                target: "< 10 MiB over \(config.samples) cycles",
                measured: String(format: "%+.2f MiB", openCloseDeltaMB),
                status: openCloseDeltaMB < 10.0 ? "within_aspirational_target" : "above_aspirational_target",
                aspirational: true,
                gating: false
            ),
        ]

        let measuredScope = [
            "Process launch to applicationDidFinishLaunching entry (when sysctl KERN_PROC_PID p_starttime is available)",
            "Warm in-app /onboard open (`AppModel.explainTask()` -> `OnboardView` layout & CATransaction flush inside real offscreen `NSWindow` at 1080x720)",
            "Synthetic `onboard start` session bind (`starting?.value` -> draft link ready) and warm close back to timeline",
            "Repeated open/close cycle `phys_footprint` delta (`task_vm_info`) as a retention/leak indicator",
            "Synthetic walkthrough share (`shareFrontWindow`) and `stopAndReview` transition timings",
            "Process `phys_footprint`, RSS, peak RSS (`task_vm_info` + `getrusage`), and single-core CPU% (`getrusage` user+sys over real wall clock) across 5 idle phases",
            "Offscreen 2x SwiftUI full-surface rasterization (`ImageRenderer` of `OnboardInAppPlate` at \(expectedPixelW)x\(expectedPixelH))",
        ]

        let notCovered = [
            "Live WindowServer display compositing, CADisplayLink vsync presentation, and animated Metal shader frame-pacing for DreamyOrb / DreamyEdgeHue",
            "Real CLI subprocess `fatfish onboard start` / `fatfish rpc` latency inside the app (synthetic mode uses in-memory SyntheticOnboardBackend; see isolated engine lane for real CLI/MCP timings)",
            "Real ScreenCaptureKit window capture, AVFoundation/Speech microphone transcription, Accessibility focus monitoring, and OnboardPipeSession I/O",
            "Cold Finder/LaunchServices/dyld app boot from cold OS page cache",
            "Real user journal (~/.local/share/fatfish, ~/.config/fatfish), host permissions, and Keychain",
        ]

        let report = BenchmarkReport(
            schema: schemaVersion,
            host: host,
            startup: startup,
            onboardOpen: openReport,
            idlePhases: idlePhases,
            aspirationalTargets: targets,
            measuredScope: measuredScope,
            notCovered: notCovered
        )

        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        guard let jsonData = try? encoder.encode(report) else {
            writeStderr("bench-onboard: failed to encode JSON report\n")
            return 1
        }

        if let outPath = config.jsonOutputPath {
            do {
                let url = URL(fileURLWithPath: outPath)
                try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
                try jsonData.write(to: url, options: .atomic)
            } catch {
                writeStderr("bench-onboard: failed to write JSON report to \(outPath): \(error.localizedDescription)\n")
                return 1
            }
        }

        switch config.format {
        case .json:
            print(String(decoding: jsonData, as: UTF8.self))
        case .text:
            print(formatTextReport(report))
        }

        return 0
    }

    // MARK: Measurement Helpers

    private static func measureOpenOnboardOnce(
        model: AppModel,
        window: NSWindow,
        clock: ContinuousClock
    ) async -> (toLayoutMs: Double, toSessionReadyMs: Double)? {
        guard !model.onboard.isOpen else { return nil }
        let start = clock.now
        await model.explainTask()
        await Task.yield()
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        let toLayoutMs = milliseconds(start.duration(to: clock.now))

        guard model.isShowingOnboard, model.onboard.isOpen else { return nil }
        let slug = await model.onboard.starting?.value
        await Task.yield()
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        let toSessionReadyMs = milliseconds(start.duration(to: clock.now))

        guard slug != nil, model.onboard.draft != nil else { return nil }
        return (toLayoutMs, toSessionReadyMs)
    }

    private static func measureCloseOnboardOnce(
        model: AppModel,
        window: NSWindow,
        clock: ContinuousClock
    ) async -> Double? {
        let start = clock.now
        model.closeOnboard()
        await Task.yield()
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        let elapsedMs = milliseconds(start.duration(to: clock.now))
        guard !model.isShowingOnboard, !model.onboard.isOpen else { return nil }
        return elapsedMs
    }

    private static func measureWalkthroughTransition(
        model: AppModel,
        window: NSWindow,
        clock: ContinuousClock
    ) async -> (shareMs: Double, stopAndReviewMs: Double)? {
        let shareStart = clock.now
        await model.onboard.shareFrontWindow()
        await Task.yield()
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        let shareMs = milliseconds(shareStart.duration(to: clock.now))
        guard model.onboard.flow.isCaptureActive, model.onboard.sharing != nil else { return nil }

        let reviewStart = clock.now
        await model.onboard.stopAndReview()
        await Task.yield()
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        let stopAndReviewMs = milliseconds(reviewStart.duration(to: clock.now))
        guard model.onboard.flow.capture == .stopped, model.onboard.review != nil else { return nil }
        return (shareMs, stopAndReviewMs)
    }

    private static func renderOnboardPlate2x(
        model: AppModel,
        expectedWidth: Int,
        expectedHeight: Int,
        clock: ContinuousClock
    ) -> Double? {
        let start = clock.now
        let renderer = ImageRenderer(
            content: OnboardInAppPlate()
                .environment(model)
                .environment(\.colorScheme, .dark)
                .environment(\.isSnapshot, true)
                .environment(\.solidSurfaces, false)
        )
        renderer.scale = 2
        guard let image = renderer.cgImage,
            image.width == expectedWidth,
            image.height == expectedHeight
        else {
            return nil
        }
        return milliseconds(start.duration(to: clock.now))
    }

    private static func measureIdlePhase(
        phase: String,
        description: String,
        idleMs: Int,
        baselineTimelineFootprintBytes: UInt64?,
        clock: ContinuousClock
    ) async -> IdlePhaseReport {
        let memStart = sampleMemory()
        let cpuStart = sampleCPU()
        let wallStart = clock.now
        try? await Task.sleep(for: .milliseconds(idleMs))
        let wallMs = max(0.001, milliseconds(wallStart.duration(to: clock.now)))
        let cpuEnd = sampleCPU()
        let memEnd = sampleMemory()

        let userDelta = max(0.0, cpuEnd.userMs - cpuStart.userMs)
        let sysDelta = max(0.0, cpuEnd.sysMs - cpuStart.sysMs)
        let totalDelta = userDelta + sysDelta
        let cpuPct = (totalDelta / wallMs) * 100.0
        let footprintDeltaMB = Double(
            Int64(bitPattern: memEnd.physFootprintBytes) &- Int64(bitPattern: memStart.physFootprintBytes)
        ) / bytesPerMiB

        let deltaVsTimelineMB: Double? = baselineTimelineFootprintBytes.map { baseline in
            round3(Double(Int64(bitPattern: memEnd.physFootprintBytes) &- Int64(bitPattern: baseline)) / bytesPerMiB)
        }

        return IdlePhaseReport(
            phase: phase,
            description: description,
            wallMs: round3(wallMs),
            cpuUserMs: round3(userDelta),
            cpuSysMs: round3(sysDelta),
            cpuTotalMs: round3(totalDelta),
            cpuPercentSingleCore: round3(cpuPct),
            memoryStart: memStart,
            memoryEnd: memEnd,
            physFootprintDeltaMB: round3(footprintDeltaMB),
            physFootprintDeltaVsTimelineMB: deltaVsTimelineMB
        )
    }

    // MARK: Darwin / Mach Telemetry

    private static func sampleMemory() -> MemorySnapshot {
        var vmInfo = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let kr = withUnsafeMutablePointer(to: &vmInfo) { ptr in
            ptr.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { rebound in
                task_info(task_self_trap(), task_flavor_t(TASK_VM_INFO), rebound, &count)
            }
        }
        var usage = rusage()
        let ruRC = getrusage(RUSAGE_SELF, &usage)
        // On Darwin (macOS), ru_maxrss is in bytes.
        let rusageMaxRss = ruRC == 0 ? UInt64(max(0, usage.ru_maxrss)) : 0

        let phys = kr == KERN_SUCCESS ? vmInfo.phys_footprint : 0
        let rss = kr == KERN_SUCCESS ? vmInfo.resident_size : 0
        let peak = kr == KERN_SUCCESS ? max(vmInfo.resident_size_peak, rusageMaxRss) : rusageMaxRss

        return MemorySnapshot(
            physFootprintBytes: phys,
            physFootprintMB: round2(Double(phys) / bytesPerMiB),
            rssBytes: rss,
            rssMB: round2(Double(rss) / bytesPerMiB),
            peakRssBytes: peak,
            peakRssMB: round2(Double(peak) / bytesPerMiB)
        )
    }

    private static func sampleCPU() -> CPUSample {
        var usage = rusage()
        guard getrusage(RUSAGE_SELF, &usage) == 0 else {
            return CPUSample(userMs: 0, sysMs: 0)
        }
        let userMs = Double(usage.ru_utime.tv_sec) * 1000.0 + Double(usage.ru_utime.tv_usec) / 1000.0
        let sysMs = Double(usage.ru_stime.tv_sec) * 1000.0 + Double(usage.ru_stime.tv_usec) / 1000.0
        return CPUSample(userMs: userMs, sysMs: sysMs)
    }

    private static func processStartElapsedMs() -> Double? {
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.size
        guard sysctl(&mib, UInt32(mib.count), &info, &size, nil, 0) == 0 else { return nil }
        var now = timeval()
        guard gettimeofday(&now, nil) == 0 else { return nil }
        let start = info.kp_proc.p_starttime
        let deltaMs = Double(now.tv_sec - start.tv_sec) * 1000.0 + Double(now.tv_usec - start.tv_usec) / 1000.0
        return deltaMs >= 0 ? deltaMs : nil
    }

    private static func currentArch() -> String {
        #if arch(arm64)
            return "arm64"
        #elseif arch(x86_64)
            return "x86_64"
        #else
            return "unknown"
        #endif
    }

    private static func currentBuildConfiguration() -> String {
        #if DEBUG
            return "debug"
        #else
            return "release"
        #endif
    }

    private static func milliseconds(_ duration: Duration) -> Double {
        let c = duration.components
        return Double(c.seconds) * 1000.0 + Double(c.attoseconds) / 1e15
    }

    private static func round2(_ value: Double) -> Double {
        (value * 100.0).rounded() / 100.0
    }

    private static func round3(_ value: Double) -> Double {
        (value * 1000.0).rounded() / 1000.0
    }

    private static func writeStderr(_ message: String) {
        FileHandle.standardError.write(Data(message.utf8))
    }

    // MARK: Human-Readable Output

    private static func formatTextReport(_ report: BenchmarkReport) -> String {
        var lines: [String] = []
        lines.append("== Fatfish Native Mac App /onboard Synthetic Benchmark ==")
        lines.append("Host: macOS \(report.host.osVersion) | arch=\(report.host.arch) | cpus=\(report.host.logicalCPUs) | ram=\(report.host.physicalMemoryGB)GiB")
        lines.append("App:  v\(report.host.appVersion) | build=\(report.host.buildConfiguration) | synthetic_mode=\(report.host.syntheticMode)")
        lines.append("")
        lines.append("-- Startup & Window Materialization (offscreen, synthetic) --")
        if let launchMs = report.startup.launchToEntryMs {
            lines.append(String(format: "  launch_to_did_finish_launching : %7.2f ms", launchMs))
        } else {
            lines.append("  launch_to_did_finish_launching : unavailable")
        }
        lines.append(String(format: "  synthetic_model_refresh        : %7.2f ms", report.startup.syntheticModelRefreshMs))
        lines.append(String(format: "  timeline_window_create_layout  : %7.2f ms", report.startup.timelineWindowCreateAndLayoutMs))
        lines.append("")
        lines.append("-- Warm /onboard Open & Transition Latency (warmup=\(report.onboardOpen.warmupIterations), samples=\(report.onboardOpen.measuredSamples)) --")
        lines.append(String(format: "  first_open_to_layout           : %7.2f ms", report.onboardOpen.firstOpenToLayoutMs))
        lines.append(String(format: "  first_open_to_session_ready    : %7.2f ms", report.onboardOpen.firstOpenToSessionReadyMs))
        lines.append(formatStatsRow("warm_open_to_layout", report.onboardOpen.warmOpenToLayout))
        lines.append(formatStatsRow("warm_open_to_session_ready", report.onboardOpen.warmOpenToSessionReady))
        lines.append(formatStatsRow("warm_close_to_timeline", report.onboardOpen.warmCloseToTimeline))
        lines.append(String(format: "  open_close_phys_footprint_delta: %+7.2f MiB (across %d cycles)", report.onboardOpen.openCloseCyclesPhysFootprintDeltaMB, report.onboardOpen.measuredSamples))
        lines.append(formatStatsRow("walkthrough_share_synthetic", report.onboardOpen.walkthroughShareSynthetic))
        lines.append(formatStatsRow("stop_and_review_synthetic", report.onboardOpen.stopAndReviewSynthetic))
        lines.append("  \(pad("first_render_2x (\(report.onboardOpen.renderedPixelSize))", 30)) : \(String(format: "%7.2f ms", report.onboardOpen.firstRender2xMs))")
        lines.append(formatStatsRow("warm_render_2x", report.onboardOpen.warmRender2x))
        lines.append("")
        lines.append("-- Idle Time, Memory (phys_footprint / RSS) & CPU --")
        for phase in report.idlePhases {
            let deltaVsTimeline = phase.physFootprintDeltaVsTimelineMB.map { String(format: " (vs timeline: %+.2f MiB)", $0) } ?? ""
            let metrics = String(
                format: "wall=%6.0fms  cpu=%5.2f%% (%5.2fms)  footprint=%6.2fMiB (delta %+.2fMiB)  rss=%6.2fMiB",
                phase.wallMs,
                phase.cpuPercentSingleCore,
                phase.cpuTotalMs,
                phase.memoryEnd.physFootprintMB,
                phase.physFootprintDeltaMB,
                phase.memoryEnd.rssMB
            )
            lines.append("  \(pad(phase.phase, 24)) \(metrics)\(deltaVsTimeline)")
        }
        lines.append("")
        lines.append("-- Aspirational Targets (informational only; never fail CI) --")
        for target in report.aspirationalTargets {
            lines.append(
                "  \(pad(target.metric, 42)) measured=\(pad(target.measured, 18)) target=\(pad(target.target, 24)) [\(target.status)]"
            )
        }
        lines.append("")
        lines.append("-- Not Covered by This Synthetic App Benchmark --")
        for item in report.notCovered {
            lines.append("  - \(item)")
        }
        return lines.joined(separator: "\n")
    }

    private static func formatStatsRow(_ name: String, _ stats: LatencyStats) -> String {
        let numbers = String(
            format: "p50=%6.2f ms  p95=%6.2f ms  min=%6.2f ms  max=%6.2f ms  mean=%6.2f ms  (n=%d)",
            stats.p50Ms, stats.p95Ms, stats.minMs, stats.maxMs, stats.meanMs, stats.samples
        )
        return "  \(pad(name, 30)) : \(numbers)"
    }

    private static func pad(_ text: String, _ width: Int) -> String {
        text.count >= width ? text : text + String(repeating: " ", count: width - text.count)
    }
}
