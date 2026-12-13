import AppKit
import SwiftUI
import Testing

@testable import FatfishOnboard

/// Where the orb's panel goes on displays of every size, and what it does with the keyboard and the
/// pointer. Synthetic frames only: nothing here reads a real display.
@MainActor
@Suite struct OnboardHUDPanelGeometryTests {
    static let inset: CGFloat = 12
    static let orb = NSSize(width: 56, height: 56)
    static let sheet = NSSize(width: 364, height: 460)

    @Test func onALaptopTheBoxSitsInTheTopRightCorner() {
        let area = NSRect(x: 0, y: 0, width: 1512, height: 944)
        #expect(OnboardHUDPanel.frame(for: Self.orb, in: area, inset: Self.inset) == NSRect(x: 1444, y: 876, width: 56, height: 56))
        let sheet = OnboardHUDPanel.frame(for: Self.sheet, in: area, inset: Self.inset)
        #expect(sheet.maxX == 1500 && sheet.maxY == 932 && sheet.size == Self.sheet)
    }

    /// A display to the left of and above the main one has negative coordinates.
    @Test func onASecondaryDisplayItStaysOnThatDisplay() {
        let area = NSRect(x: -1440, y: 900, width: 1440, height: 875)
        let frame = OnboardHUDPanel.frame(for: Self.sheet, in: area, inset: Self.inset)
        #expect(frame.maxX == -12 && frame.maxY == 1763)
        #expect(area.contains(frame))
    }

    /// Too short for the brief: the box gives up its bottom, keeps its corner, and never leaves the
    /// display for the one below it.
    @Test func onAShortDisplayTheBoxShrinksInsteadOfSpilling() {
        let area = NSRect(x: 0, y: 1000, width: 1024, height: 360)
        let frame = OnboardHUDPanel.frame(for: Self.sheet, in: area, inset: Self.inset)
        #expect(frame.maxX == 1012 && frame.maxY == 1348)
        #expect(frame.height == 336 && frame.width == Self.sheet.width)
        #expect(frame.minY >= area.minY + Self.inset)
    }

    @Test func onANarrowDisplayTheBoxShrinksFromTheLeft() {
        let area = NSRect(x: 0, y: 0, width: 300, height: 800)
        let frame = OnboardHUDPanel.frame(for: Self.sheet, in: area, inset: Self.inset)
        #expect(frame.minX == Self.inset && frame.maxX == 288)
    }

    @Test func anEmptyAreaGivesAnEmptyBoxNotANegativeOne() {
        let frame = OnboardHUDPanel.frame(for: Self.sheet, in: .zero, inset: Self.inset)
        #expect(frame.width == 0 && frame.height == 0)
    }

    @Test func placingTheSameBoxTwiceLeavesItWhereItIs() {
        let panel = OnboardHUDPanel()
        let area = NSRect(x: 0, y: 0, width: 1280, height: 775)
        panel.show(Color.clear, size: Self.orb, in: area, inset: Self.inset)
        let first = panel.frame
        panel.place(size: Self.orb, in: area, inset: Self.inset)
        #expect(panel.frame == first)
        panel.place(size: Self.sheet, in: NSRect(x: 0, y: 0, width: 1280, height: 300), inset: Self.inset)
        #expect(panel.frame.maxY == 288 && panel.frame.height == 276)
        panel.hide()
    }

    /// A panel that never had the keyboard has nothing to give back, and stays where it is.
    @Test func returningTheKeyboardIsANoOpWhenThePanelIsNotKey() {
        let panel = OnboardHUDPanel()
        let area = NSRect(x: 0, y: 0, width: 1280, height: 775)
        panel.show(Color.clear, size: Self.orb, in: area, inset: Self.inset)
        #expect(!panel.isKeyWindow)
        let visible = panel.isVisible
        panel.returnKeyboard()
        #expect(panel.isVisible == visible)
        panel.hide()
    }

    @Test func neitherPanelAnimatesItsOwnOrdering() {
        #expect(OnboardHUDPanel().animationBehavior == .none)
        #expect(OnboardEdgeGlowPanel().animationBehavior == .none)
    }
}
