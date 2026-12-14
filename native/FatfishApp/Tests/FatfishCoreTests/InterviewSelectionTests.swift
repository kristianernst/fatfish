import Foundation
import Testing
@testable import FatfishCore

@Suite struct InterviewSelectionTests {
    @Test func browserSignInAndCallbackTitlesStayOutOfCaptures() {
        for title in ["Sign in with ChatGPT", "auth.openai.com", "127.0.0.1:61000/auth/callback?state=synthetic"] {
            #expect(WindowExclusion.checkWindowTitle(title, bundleID: "com.apple.Safari") == .excludedApp)
        }
        #expect(WindowExclusion.checkWindowTitle("127.0.0.1:4100/dashboard", bundleID: "com.apple.Safari") == nil)
    }

    @Test func previewContainsOnlyConfirmedAnswersAndTheReviewedAction() async throws {
        let backend = SyntheticOnboardBackend()
        let client = OnboardClient(backend: backend)
        let session = try await client.start()
        let link = try #require(OnboardLink(slug: session.slug, sessionID: session.sessionUuid))
        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { _ = await recorder.send(message) }
        _ = try await recorder.finish()
        let review = try await client.bound(to: link).review()
        var brief = TaskBrief(title: "Private title")
        _ = brief.add("Email test@example.invalid about exports", to: .goal, state: .confirmed)
        _ = brief.add("Probably use the shipping page", to: .why, state: .inferred)
        _ = brief.add("Never send", to: .notes, state: .redacted)
        let picked = InterviewSelection(brief: brief, review: review, selectedStep: nil)
        #expect(picked.text.contains("Opened the payment step") && picked.text.contains("about exports"))
        for privateText in ["Private title", "test@example", "Probably", "Never send", "Apple Pay goes above", "Pay by card"] {
            #expect(!picked.text.contains(privateText))
        }
        let picture = try #require(picked.picture)
        #expect(picture.sequence == review.steps.first?.reference)
        #expect(picture.timestamp == review.timestamp(for: picture.sequence))
        #expect(InterviewSelection.approved(text: picked.text, picture: nil)?.picture == nil)
        let question = OnboardPrompt(id: "chatgpt-test", section: .doneWhen, text: "Which wallets?")
        let first = try #require(review.steps.first)
        #expect(question.about(first) == question)
    }

    @Test func editedTextNeedsASecondLookAfterCleaning() {
        let unsafe = "Someone@example.com\u{202E} with password=synthetic-secret"
        #expect(InterviewSelection.approved(text: unsafe, picture: nil) == nil)
        let clean = InterviewSelection.clean(unsafe)
        #expect(!clean.contains("@") && !clean.contains("\u{202E}") && !clean.contains("synthetic-secret"))
        #expect(InterviewSelection.approved(text: clean, picture: nil)?.text == clean)
        let empty = InterviewSelection(brief: TaskBrief(title: "Unshared"), review: nil, selectedStep: nil)
        #expect(empty.text.isEmpty && empty.picture == nil)
        #expect(InterviewSelection.approved(text: empty.text, picture: nil) == nil)
    }
}
