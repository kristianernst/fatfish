import FatfishCore
import SwiftUI

/// A made-up window's picture, drawn, since the made-up journal keeps no pixels. These stand for
/// other apps' pixels, so their colours are those apps' and nothing here reads the palette. Light
/// and dark follow the colour scheme as a real app's would; the code editor is dark either way.
struct MiniWindow: View {
    @Environment(\.colorScheme) private var scheme
    let picture: SyntheticFatfishData.Picture
    let title: String

    /// Laid out at this size and scaled to fit, so the type keeps its proportions at any width.
    private static let size = CGSize(width: 640, height: 400)

    var body: some View {
        let paint = Paint(dark: scheme == .dark || picture == .code)
        GeometryReader { proxy in
            VStack(spacing: 0) {
                TitleBar(title: title, paint: paint)
                Group {
                    switch picture {
                    case .paymentForm: DesignTool(step: .payment, paint: paint)
                    case .shippingForm: DesignTool(step: .shipping, paint: paint)
                    case .document: BrowserPage(paint: paint)
                    case .code: CodeEditor(paint: paint)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .frame(width: Self.size.width, height: Self.size.height)
            .background(paint.window)
            .scaleEffect(proxy.size.width / Self.size.width, anchor: .topLeading)
        }
        .aspectRatio(Self.size.width / Self.size.height, contentMode: .fit)
    }
}

private struct Paint {
    let dark: Bool
    var window: Color { RGB(dark ? 0x1C1C1F : 0xFFFFFF).color }
    var chrome: Color { RGB(dark ? 0x26262A : 0xF4F4F6).color }
    var canvas: Color { RGB(dark ? 0x2E2E33 : 0xE7E8EB).color }
    var text: Color { RGB(dark ? 0xE9E9EC : 0x1D1D1F).color }
    var muted: Color { RGB(dark ? 0x8E8E95 : 0x86898F).color }
    var hairline: Color { dark ? .white.opacity(0.08) : .black.opacity(0.08) }
    /// A design tool's selection.
    let accent = RGB(0x3B82F6).color
}

private struct TitleBar: View {
    let title: String
    let paint: Paint

    var body: some View {
        ZStack {
            Text(title).font(.system(size: 11, weight: .medium)).foregroundStyle(paint.muted).lineLimit(1).padding(.horizontal, 84)
            HStack(spacing: 7) {
                ForEach([RGB(0xFF5F57), RGB(0xFEBC2E), RGB(0x28C840)], id: \.hex) { Circle().fill($0.color).frame(width: 10, height: 10) }
                Spacer()
            }
            .padding(.leading, 12)
        }
        .frame(height: 30)
        .background(paint.chrome)
        .overlay(alignment: .bottom) { paint.hairline.frame(height: 1) }
    }
}

// MARK: Design tool

private enum Step {
    case payment, shipping
}

/// Layers, a checkout artboard with one layer selected, and the inspector.
private struct DesignTool: View {
    let step: Step
    let paint: Paint

    var body: some View {
        HStack(spacing: 0) {
            Panel(paint: paint, title: "Layers", rows: step == .payment
                ? ["Payment", "Apple Pay", "Divider", "Card number", "Expiry", "CVC", "Name on card", "Pay button"]
                : ["Shipping", "Full name", "Address", "City", "Postcode", "Delivery", "Continue"], selected: 1)
            ZStack {
                paint.canvas
                VStack(alignment: .leading, spacing: 6) {
                    Text(step == .payment ? "Payment — desktop" : "Shipping — desktop").font(.system(size: 9.5, weight: .medium)).foregroundStyle(paint.muted)
                    Artboard(step: step, accent: paint.accent)
                }
            }
            Panel(paint: paint, title: "Design", rows: ["Frame", "W 360   H 520", "Fill   FFFFFF", "Stroke   D1D5DB", "Radius   6", "Auto layout", "Vertical · 10"], selected: nil)
        }
    }
}

private struct Panel: View {
    let paint: Paint
    let title: String
    let rows: [String]
    let selected: Int?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.system(size: 10, weight: .semibold)).foregroundStyle(paint.text).padding(.bottom, 6)
            ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                Text(row)
                    .font(.system(size: 9.5))
                    .foregroundStyle(index == selected ? paint.text : paint.muted)
                    .lineLimit(1)
                    .padding(.horizontal, 6)
                    .frame(maxWidth: .infinity, minHeight: 18, alignment: .leading)
                    .background(index == selected ? paint.accent.opacity(0.18) : .clear, in: .rect(cornerRadius: 4))
            }
            Spacer(minLength: 0)
        }
        .padding(10)
        .frame(width: 124)
        .background(paint.chrome)
    }
}

/// The checkout as designed: always on white, as an artboard is.
private struct Artboard: View {
    let step: Step
    let accent: Color

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            Text(step == .payment ? "Payment" : "Shipping").font(.system(size: 15, weight: .semibold)).foregroundStyle(Self.ink)
            switch step {
            case .payment:
                HStack(spacing: 3) {
                    Image(systemName: "apple.logo")
                    Text("Pay")
                }
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity, minHeight: 28)
                .background(.black, in: .rect(cornerRadius: 5))
                .padding(2)
                .overlay { RoundedRectangle(cornerRadius: 6).strokeBorder(accent, lineWidth: 1.5) }
                HStack(spacing: 6) {
                    Self.rule
                    Text("or pay with card").font(.system(size: 8)).foregroundStyle(Self.quiet).fixedSize()
                    Self.rule
                }
                Field(label: "Card number", value: "4242 4242 4242 4242")
                HStack(alignment: .top, spacing: 8) {
                    Field(label: "Expiry", value: "MM / YY")
                    Field(label: "CVC", value: "123", hint: "3 digits on the back")
                }
                Field(label: "Name on card", value: "Full name")
                Self.button("Pay €48.00")
            case .shipping:
                Field(label: "Full name", value: "Full name")
                Field(label: "Address", value: "Street and number")
                HStack(spacing: 8) {
                    Field(label: "City", value: "City")
                    Field(label: "Postcode", value: "0000")
                }
                Option(title: "Standard · 3–5 days", price: "Free", on: true)
                Option(title: "Express · next day", price: "€9", on: false)
                Self.button("Continue to payment")
            }
        }
        .padding(16)
        .frame(width: 232)
        .background(.white, in: .rect(cornerRadius: 6))
        .compositingGroup()
        .shadow(color: .black.opacity(0.12), radius: 6, y: 2)
    }

    static let ink = RGB(0x111827).color
    static let quiet = RGB(0x6B7280).color
    static let edge = RGB(0xD1D5DB).color
    static var rule: some View { edge.frame(height: 1) }

    static func button(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 10.5, weight: .semibold))
            .foregroundStyle(.white)
            .frame(maxWidth: .infinity, minHeight: 28)
            .background(ink, in: .rect(cornerRadius: 5))
            .padding(.top, 3)
    }
}

private struct Field: View {
    let label: String
    let value: String
    var hint: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).font(.system(size: 8, weight: .medium)).foregroundStyle(Artboard.quiet)
            Text(value)
                .font(.system(size: 9.5))
                .foregroundStyle(RGB(0x9CA3AF).color)
                .lineLimit(1)
                .padding(.horizontal, 7)
                .frame(maxWidth: .infinity, minHeight: 24, alignment: .leading)
                .overlay { RoundedRectangle(cornerRadius: 5).strokeBorder(Artboard.edge, lineWidth: 1) }
            if let hint { Text(hint).font(.system(size: 7)).foregroundStyle(RGB(0xB0B4BB).color) }
        }
    }
}

private struct Option: View {
    let title: String
    let price: String
    let on: Bool

    var body: some View {
        HStack(spacing: 7) {
            Circle()
                .strokeBorder(on ? Artboard.ink : Artboard.edge, lineWidth: on ? 3.5 : 1)
                .frame(width: 11, height: 11)
            Text(title).font(.system(size: 9.5)).foregroundStyle(Artboard.ink)
            Spacer(minLength: 4)
            Text(price).font(.system(size: 9.5, weight: .medium)).foregroundStyle(Artboard.ink)
        }
        .padding(.horizontal, 8)
        .frame(minHeight: 26)
        .overlay { RoundedRectangle(cornerRadius: 5).strokeBorder(on ? Artboard.ink.opacity(0.6) : Artboard.edge, lineWidth: 1) }
    }
}

// MARK: Browser

private struct BrowserPage: View {
    let paint: Paint

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "chevron.left")
                Image(systemName: "chevron.right").opacity(0.4)
                HStack(spacing: 5) {
                    Image(systemName: "lock.fill").font(.system(size: 7))
                    Text("rfcs.example.org/0042")
                }
                .padding(.horizontal, 10)
                .frame(width: 260, height: 20)
                .background(paint.canvas.opacity(0.7), in: .capsule)
                .frame(maxWidth: .infinity)
            }
            .font(.system(size: 9.5))
            .foregroundStyle(paint.muted)
            .padding(.horizontal, 14)
            .frame(height: 30)
            .background(paint.chrome)
            .overlay(alignment: .bottom) { paint.hairline.frame(height: 1) }

            VStack(alignment: .leading, spacing: 8) {
                Text("RFC 0042 · Draft").font(.system(size: 9.5, weight: .medium)).foregroundStyle(paint.muted)
                Text("Brief objects").font(.system(size: 22, weight: .bold)).foregroundStyle(paint.text)
                Text("Proposed Dec 3 · 6 comments").font(.system(size: 9.5)).foregroundStyle(paint.muted)
                paint.hairline.frame(height: 1).padding(.vertical, 4)
                Text("Payment order").font(.system(size: 13, weight: .semibold)).foregroundStyle(paint.text)
                paragraph("Wallet buttons sit above the card form. A buyer who has one never scrolls past fields they will not fill.")
                paragraph("Card entry follows, one field to a line. A hint stays under its field, never in a tooltip.")
                Text("Open questions").font(.system(size: 13, weight: .semibold)).foregroundStyle(paint.text).padding(.top, 4)
                paragraph("•  Should a brief carry its evidence inline or by reference?")
            }
            .frame(width: 380, alignment: .leading)
            .padding(.top, 26)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
    }

    private func paragraph(_ text: String) -> some View {
        Text(text).font(.system(size: 11)).lineSpacing(3).foregroundStyle(paint.text.opacity(0.82)).fixedSize(horizontal: false, vertical: true)
    }
}

// MARK: Code editor

private struct CodeEditor: View {
    let paint: Paint

    private enum Change {
        case same, removed, added
    }

    private static let keyword = Color(red: 1, green: 0.48, blue: 0.70)
    private static let string = Color(red: 0.99, green: 0.76, blue: 0.36)
    private static let comment = Color(red: 0.45, green: 0.78, blue: 0.47)
    private static let plain = Color(red: 0.80, green: 0.84, blue: 0.90)

    private static let lines: [(number: Int, change: Change, text: String, color: Color)] = [
        (10, .same, "use std::cmp::Reverse;", keyword),
        (11, .same, "", plain),
        (12, .same, "/// Recent windows first, then older notes.", comment),
        (13, .same, "pub fn rank(items: &[Item], now: Instant) -> Vec<Item> {", keyword),
        (14, .removed, "    items.iter().sorted_by_key(|i| i.kind).collect()", plain),
        (14, .added, "    let mut ranked = items.to_vec();", plain),
        (15, .added, "    ranked.sort_by_key(|i| (Reverse(i.seen_at), i.kind));", plain),
        (16, .added, "    ranked", plain),
        (17, .same, "}", keyword),
        (18, .same, "", plain),
        (19, .same, "#[test]", string),
        (20, .same, "fn recent_windows_rank_above_older_notes() {", keyword),
        (21, .same, "    let ranked = rank(&fixture(), EPOCH);", plain),
        (22, .same, "    assert_eq!(ranked[0].kind, Kind::Window);", plain),
        (23, .same, "}", keyword),
    ]

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                Text("FATFISH").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(paint.muted).padding(.bottom, 3)
                file("src", folder: true, depth: 0)
                file("engine", folder: true, depth: 1)
                file("lens.rs", depth: 2, open: true)
                file("moments.rs", depth: 2)
                file("tests", folder: true, depth: 0)
                file("lens_test.rs", depth: 1)
                Spacer(minLength: 0)
            }
            .padding(10)
            .frame(width: 128, alignment: .leading)
            .background(RGB(0x141518).color)

            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 0) {
                    tab("lens.rs", active: true)
                    tab("moments.rs", active: false)
                    Spacer()
                }
                .background(RGB(0x141518).color)
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(Self.lines.enumerated()), id: \.offset) { _, line in row(line) }
                }
                .padding(.top, 8)
                Spacer(minLength: 0)
            }
            .background(RGB(0x0D1117).color)
        }
    }

    private func file(_ name: String, folder: Bool = false, depth: CGFloat, open: Bool = false) -> some View {
        HStack(spacing: 5) {
            Image(systemName: folder ? "folder" : "doc.text").font(.system(size: 8))
            Text(name).font(.system(size: 9.5))
        }
        .foregroundStyle(open ? paint.text : paint.muted)
        .padding(.leading, depth * 10)
    }

    private func tab(_ name: String, active: Bool) -> some View {
        Text(name)
            .font(.system(size: 9.5))
            .foregroundStyle(active ? paint.text : paint.muted)
            .padding(.horizontal, 14)
            .frame(height: 26)
            .background(active ? RGB(0x0D1117).color : .clear)
    }

    private func row(_ line: (number: Int, change: Change, text: String, color: Color)) -> some View {
        let tint: Color? = switch line.change {
        case .same: nil
        case .removed: Color(red: 0.97, green: 0.32, blue: 0.29)
        case .added: Color(red: 0.25, green: 0.73, blue: 0.31)
        }
        return HStack(spacing: 0) {
            Text(line.change == .removed ? "" : "\(line.number)")
                .foregroundStyle(Color(white: 0.38))
                .frame(width: 30, alignment: .trailing)
            Text(line.change == .removed ? "−" : line.change == .added ? "+" : "")
                .foregroundStyle(tint ?? .clear)
                .frame(width: 18)
            Text(line.text).foregroundStyle(line.color)
            Spacer(minLength: 0)
        }
        .font(.system(size: 10.5, design: .monospaced))
        .lineLimit(1)
        .frame(height: 17)
        .background(tint.map { $0.opacity(0.14) } ?? .clear)
    }
}
