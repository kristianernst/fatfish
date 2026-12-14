import Foundation
import Testing

@testable import FatfishCore

private func text(_ message: OnboardWireMessage) -> String? {
    message.line().map { String(decoding: $0, as: UTF8.self) }
}

private let png = SyntheticOnboardData.pixel

/// Each line matches `src/onboard/record.rs` `WireMessage`: its tag and its field names.
@Suite struct OnboardWireMessageTests {
    @Test func aFrameCarriesItsPixelsAsBase64AndLeavesDefaultsOff() {
        #expect(text(.frame(.init(tsMs: 1000, png: png))) == #"{"png_b64":"\#(png.base64EncodedString())","trigger":"visual","ts_ms":1000,"type":"frame"}"# + "\n")
    }

    @Test func aFrameNamesEveryFieldAsTheRecorderDoes() throws {
        var frame = OnboardWireMessage.Frame(tsMs: 2000, png: png)
        frame.trigger = "click"
        frame.app = "Design"
        frame.bundle = "example.design"
        frame.windowTitle = "Payment step"
        frame.url = "https://example.org/a/b"
        frame.cursorX = 412
        frame.cursorY = 288
        frame.dirtyRect = .init(x: 1, y: 2, width: 30, height: 40)
        frame.axDiff = "+ button"
        frame.axDelta = 0.25
        frame.ocrText = "Keep Apple Pay above the card form"
        frame.forceKeep = true
        frame.userPinned = true
        let line = try #require(OnboardWireMessage.frame(frame).line())
        let object = try #require(JSONSerialization.jsonObject(with: line) as? [String: Any])
        #expect(Set(object.keys) == [
            "type", "ts_ms", "trigger", "app", "bundle", "window_title", "url", "cursor_x", "cursor_y", "dirty_rect", "png_b64", "ax_diff",
            "ax_delta", "ocr_text", "force_keep", "user_pinned",
        ])
        #expect(object["dirty_rect"] as? [String: Int] == ["x": 1, "y": 2, "width": 30, "height": 40])
        #expect(object["url"] as? String == "https://example.org/a/b")
        #expect(object["ocr_text"] as? String == "Keep Apple Pay above the card form")
    }

    @Test func frameOCRTextRoundTripsAndOmitsNilOrEmpty() throws {
        // Omitted when nil, empty, whitespace-only, or NUL-only.
        for empty in [nil, "", "   \n\t  ", "\0"] {
            var frame = OnboardWireMessage.Frame(tsMs: 3000, png: png)
            frame.ocrText = empty
            let line = try #require(OnboardWireMessage.frame(frame).line())
            let object = try #require(JSONSerialization.jsonObject(with: line) as? [String: Any])
            #expect(object["ocr_text"] == nil)
        }

        // Encoded cleanly with newlines preserved and NULs stripped when present.
        var keyframe = OnboardWireMessage.Frame(tsMs: 4000, png: png)
        keyframe.forceKeep = true
        keyframe.ocrText = "Keep Apple Pay\0\nPrimary CTA #1E2430"
        let line = try #require(OnboardWireMessage.frame(keyframe).line())
        let decoded = try JSONDecoder().decode(DecodedWireFrame.self, from: line)
        #expect(decoded.type == "frame")
        #expect(decoded.tsMs == 4000)
        #expect(decoded.forceKeep == true)
        #expect(decoded.ocrText == "Keep Apple Pay\nPrimary CTA #1E2430")
    }

    private struct DecodedWireFrame: Decodable {
        let type: String
        let tsMs: Int64
        let forceKeep: Bool?
        let ocrText: String?

        enum CodingKeys: String, CodingKey {
            case type
            case tsMs = "ts_ms"
            case forceKeep = "force_keep"
            case ocrText = "ocr_text"
        }
    }

    @Test func theOtherMessagesAreSpelledAsTheRecorderReadsThem() {
        var click = OnboardWireMessage.Event(tsMs: 2200, kind: "click")
        click.app = "Terminal"
        click.x = 10
        click.y = 10
        #expect(text(.event(click)) == #"{"app":"Terminal","kind":"click","ts_ms":2200,"type":"event","x":10,"y":10}"# + "\n")
        #expect(text(.transcriptWord(startMs: 5100, endMs: 5300, word: "hello", confidence: 0.5, pass: 2))
            == #"{"confidence":0.5,"end_ms":5300,"pass":2,"start_ms":5100,"type":"transcript_word","word":"hello"}"# + "\n")
        #expect(text(.taint(tsMs: 2500, windowMs: OnboardWireMessage.taintWindowMs, reason: .secureField))
            == #"{"reason":"secure_field","ts_ms":2500,"type":"taint","window_ms":2500}"# + "\n")
        #expect(text(.pin(tsMs: 4000, frameSeq: nil)) == #"{"ts_ms":4000,"type":"pin"}"# + "\n")
        #expect(text(.pin(tsMs: nil, frameSeq: 7)) == #"{"frame_seq":7,"type":"pin"}"# + "\n")
        #expect(text(.pause) == #"{"type":"pause"}"# + "\n")
        #expect(text(.resume) == #"{"type":"resume"}"# + "\n")
        #expect(text(.stop(tsMs: 9000)) == #"{"ts_ms":9000,"type":"stop"}"# + "\n")
        #expect(text(.stop(tsMs: nil)) == #"{"type":"stop"}"# + "\n")
    }

    @Test func everyTaintReasonIsSnakeCase() {
        #expect([TaintReason.secureField, .excludedApp, .privateWindow, .removed].map(\.rawValue)
            == ["secure_field", "excluded_app", "private_window", "user_removed"])
    }

    /// The privacy invariant: a key press has no message, and one dressed as an event is not written.
    @Test(arguments: ["key", "keydown", "keyup", "keystroke", "keypress", "text_input", "key_down", "key_up", "key_press", "raw_key", "key_event", " KeyDown "])
    func noKeystrokeCanBePutOnThePipe(kind: String) {
        #expect(OnboardWireMessage.isKeystrokeKind(kind))
        #expect(OnboardWireMessage.event(.init(tsMs: 1, kind: kind)).line() == nil)
    }

    @Test func pointerAndFocusEventsAreWritten() {
        for kind in ["click", "dwell", "focus"] {
            #expect(!OnboardWireMessage.isKeystrokeKind(kind))
            #expect(OnboardWireMessage.event(.init(tsMs: 1, kind: kind)).line() != nil)
        }
    }

    @Test func textIsValidUTF8WithNoNUL() throws {
        var frame = OnboardWireMessage.Frame(tsMs: 1, png: png)
        frame.windowTitle = "a\0b"
        frame.app = "\0"
        let line = try #require(OnboardWireMessage.frame(frame).line())
        let object = try #require(JSONSerialization.jsonObject(with: line) as? [String: Any])
        #expect(object["window_title"] as? String == "ab")
        #expect(object["app"] == nil)
        #expect(OnboardWireMessage.clean(String(decoding: [0x61, 0xFF, 0x62] as [UInt8], as: UTF8.self)) == "a\u{FFFD}b")

        // Event kind and detail also clean NULs, and a disguised keystroke with NUL is still refused.
        var event = OnboardWireMessage.Event(tsMs: 2, kind: "cl\0ick")
        event.detail = ["bu\0tton": "ri\0ght", "\0": "ignored"]
        let eventLine = try #require(OnboardWireMessage.event(event).line())
        let eventObject = try #require(JSONSerialization.jsonObject(with: eventLine) as? [String: Any])
        #expect(eventObject["kind"] as? String == "click")
        #expect(eventObject["detail"] as? [String: String] == ["button": "right"])
        #expect(OnboardWireMessage.event(.init(tsMs: 3, kind: "key\0down")).line() == nil)
    }

    @Test func aLineTheRecorderWouldDropIsNotWritten() {
        #expect(OnboardWireMessage.frame(.init(tsMs: 1, png: Data(count: OnboardWireMessage.maxLineBytes))).line() == nil)
        #expect(OnboardWireMessage.maxLineBytes == 16 * 1024 * 1024)
    }
}

/// Each reply is the JSON line src/bin/fatfish/onboard.rs prints, copied field for field.
@Suite struct OnboardReplyTests {
    private func decode<R: Decodable>(_ type: R.Type, _ json: String) throws -> R {
        try RPCCodec.result(type, stdout: Data((json + "\n").utf8))
    }

    @Test func start() throws {
        let reply = try decode(OnboardStart.self, #"""
            {"v":1,"ok":true,"session_uuid":"5d02c11e-0000-4000-8000-000000000033","slug":"main-5d02c1","mode":"walkthrough","status":"waiting_for_person","initial_guess":{"repo":"fatfish","branch":"main","dirty_files":["M src/lib.rs"],"recent_commits":["8e701a4 Initial commit"],"recent_context_2h":["- [note n1] hello"],"guess":"Repo: fatfish, branch: main, dirty files: 1, recent commits: 1"}}
            """#)
        #expect(reply.slug == "main-5d02c1")
        #expect(reply.initialGuess.repo == "fatfish")
        #expect(reply.initialGuess.branch == "main")
        #expect(reply.initialGuess.dirtyFiles == ["M src/lib.rs"])
    }

    @Test func poll() throws {
        let reply = try decode(OnboardPoll.self, #"""
            {"v":1,"ok":true,"session_uuid":"u","slug":"s","status":"active","cursor":9,"frames":[{"seq":3,"ts_ms":1000,"trigger":"click","app":"Cursor","bundle":"","window_title":"good.rs","url":"","cursor_x":null,"cursor_y":null,"dirty_rect_json":"{}","width":800,"height":600,"png_len":1234,"has_crop":false,"ax_diff":"","tainted":false,"user_pinned":true,"agent_cited":false,"deictic_score":0.25,"scene_id":null}],"events":[{"seq":4,"ts_ms":2200,"kind":"click","app":"Terminal","bundle":"","window_title":"","url":"","x":10,"y":10,"detail_json":"{}"}],"transcript_words":[{"seq":5,"start_ms":5100,"end_ms":5300,"word":"hello","confidence":0.92,"pass":2}],"turns":[{"seq":9,"ts_ms":7000,"role":"agent","text":"Keep the legacy path?"}]}
            """#)
        #expect(reply.cursor == 9)
        #expect(!reply.shouldEndCapture(hasRecorder: true))
        #expect(reply.turns == [.init(seq: 9, role: "agent", text: "Keep the legacy path?")])
    }

    @Test func externalStopDrainsOnlyTheOwnerBeforeReview() throws {
        let draining = try decode(OnboardPoll.self, #"{"ok":true,"status":"stopping","cursor":0,"turns":[]}"#)
        #expect(draining.shouldEndCapture(hasRecorder: true))
        #expect(!draining.shouldEndCapture(hasRecorder: false))
        let ready = try decode(OnboardPoll.self, #"{"ok":true,"status":"stopped","cursor":0,"turns":[]}"#)
        #expect(ready.shouldEndCapture(hasRecorder: false))
    }

    @Test func theOneLineReplies() throws {
        #expect(try decode(OnboardSay.self, #"{"v":1,"ok":true,"seq":4,"role":"human"}"#).seq == 4)
        #expect(try decode(OnboardBriefSaved.self, #"{"v":1,"ok":true,"slug":"s","anchors":["repo:fatfish"],"bytes":120}"#).slug == "s")
        let status = try decode(OnboardSessionStatus.self, #"""
            {"v":1,"ok":true,"active":true,"paused":false,"expired":false,"session_id":"abc","duration_secs":1800,"remaining_secs":1740,"allow_apps":["Design"],"auto_paused_reason":null}
            """#)
        #expect(status.active && !status.paused)
        let receipt = try decode(OnboardConfirm.self, #"""
            {"v":1,"ok":true,"receipt":{"session_id":"u","slug":"s","brief_item_id":"0123abcd","scenes_committed":3,"frames_committed":12,"anchors_linked":2,"hot_shredded":true,"shred_elapsed_ms":4.2,"hold_until_ms":null,"compaction":{"selected_seqs":[1]}}}
            """#).receipt
        #expect(receipt.briefItemId == "0123abcd")
        #expect(try decode(OnboardDiscard.self, #"{"v":1,"ok":true,"slug":"s","shred":{"session_uuid":"u","elapsed_ms":3.5,"files_removed":2}}"#).slug == "s")
        let stats = try OnboardRecordStats.read(Data(#"""
            {"v":1,"ok":true,"slug":"s","stats":{"lines_read":9,"malformed_lines":0,"frames_accepted":3,"frames_dropped_visual":1,"events_accepted":1,"words_accepted":0,"audio_chunks_accepted":0,"keystroke_rejects":1,"secret_drops":2,"taint_events":1,"paused_drops":0,"stopped":true}}
            """#.utf8))
        #expect(stats.keystrokeRejects == 1 && stats.secretDrops == 2 && stats.stopped)
        #expect(throws: FatfishError.refused(code: "session_not_active")) {
            try OnboardRecordStats.read(Data(#"{"v":1,"ok":false,"code":"session_not_active","error":"No active bounded capture session."}"#.utf8))
        }
    }

    /// onboard.rs prints `{"v":1,"ok":false,"code":…,"error":…}` and exits 1, 2 or 64.
    @Test func aRefusalKeepsItsCode() {
        func refusal(_ code: String) -> FatfishError? {
            do {
                _ = try decode(OnboardConfirm.self, #"{"v":1,"ok":false,"code":"\#(code)","error":"Confirmation requires an interactive human TTY."}"#)
                return nil
            } catch {
                return error as? FatfishError
            }
        }
        #expect(refusal("tty_required") == .refused(code: "tty_required"))
        #expect(refusal("session_not_active") == .refused(code: "session_not_active"))
        #expect(refusal("not_found") == .notFound)
        #expect(refusal("usage") == .usage)
    }
}
