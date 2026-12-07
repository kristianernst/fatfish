import SwiftUI

/// What a floating fatfish surface may find itself over. These are other apps' pixels, so their
/// colours are theirs: nothing here follows the palette or the colour scheme.
enum Backdrop: String, CaseIterable, Identifiable {
    case whiteDocument = "white-document"
    case darkEditor = "dark-editor"
    case vividScene = "vivid-scene"

    var id: Self { self }

    var title: String {
        switch self {
        case .whiteDocument: "White document"
        case .darkEditor: "Dark code editor"
        case .vividScene: "Vivid scene"
        }
    }
}

struct BackdropView: View {
    let backdrop: Backdrop

    var body: some View {
        switch backdrop {
        case .whiteDocument: WhiteDocument()
        case .darkEditor: DarkEditor()
        case .vividScene: VividScene()
        }
    }
}

private struct WhiteDocument: View {
    private let paragraph = """
        The harbour committee met on the second floor of the old customs house, where the windows \
        face the water and the radiators knock. Nobody could find last season's ledger, so the \
        mooring fees were read out from memory and agreed by a show of hands. The ferry timetable \
        was moved by ten minutes to suit the bakery. A motion to repaint the lighthouse door was \
        carried, the colour to be decided once the samples arrive.
        """

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text("Minutes of an invented meeting")
                .font(.system(size: 28, weight: .bold, design: .serif))
            ForEach(0..<12, id: \.self) { _ in
                Text(paragraph).font(.system(size: 15, design: .serif)).lineSpacing(5).fixedSize(horizontal: false, vertical: true)
            }
        }
        .foregroundStyle(.black)
        .padding(.horizontal, 40)
        .padding(.top, 72)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(.white)
        .clipped()
    }
}

private struct DarkEditor: View {
    private static let keyword = Color(red: 1, green: 0.48, blue: 0.70)
    private static let string = Color(red: 0.99, green: 0.76, blue: 0.36)
    private static let comment = Color(red: 0.45, green: 0.78, blue: 0.47)
    private static let plain = Color(red: 0.80, green: 0.84, blue: 0.90)

    private static let lines: [(String, Color)] = [
        ("// An invented clock, for a test that must not sleep.", comment),
        ("pub struct ManualClock { now: Instant }", keyword),
        ("", plain),
        ("impl ManualClock {", keyword),
        ("    pub fn advance(&mut self, by: Duration) {", plain),
        ("        self.now += by;", plain),
        ("    }", plain),
        ("}", keyword),
        ("", plain),
        ("#[test]", string),
        ("fn refresh_fires_once_the_token_is_stale() {", keyword),
        ("    let mut clock = ManualClock::starting_at(EPOCH);", plain),
        ("    let session = Session::with(\"synthetic-token\", &clock);", string),
        ("    clock.advance(Duration::from_secs(3600));", plain),
        ("    assert!(session.needs_refresh());", plain),
        ("}", keyword),
        ("", plain),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(0..<48, id: \.self) { row in
                let (text, color) = Self.lines[row % Self.lines.count]
                HStack(spacing: 18) {
                    Text(String(row + 1))
                        .frame(width: 30, alignment: .trailing)
                        .foregroundStyle(Color(white: 0.38))
                    Text(text).foregroundStyle(color)
                }
            }
        }
        .font(.system(size: 13, design: .monospaced))
        .lineLimit(1)
        .padding(.leading, 20)
        .padding(.top, 64)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Color(red: 0.05, green: 0.07, blue: 0.09))
        .clipped()
    }
}

private struct VividScene: View {
    var body: some View {
        MeshGradient(
            width: 3, height: 3,
            points: [
                [0, 0], [0.5, 0], [1, 0],
                [0, 0.5], [0.62, 0.38], [1, 0.5],
                [0, 1], [0.5, 1], [1, 1],
            ],
            colors: [
                Color(red: 1.00, green: 0.18, blue: 0.48), Color(red: 1.00, green: 0.58, blue: 0.00), Color(red: 1.00, green: 0.92, blue: 0.10),
                Color(red: 0.62, green: 0.10, blue: 0.95), Color(red: 1.00, green: 0.30, blue: 0.20), Color(red: 0.10, green: 0.90, blue: 0.75),
                Color(red: 0.05, green: 0.25, blue: 1.00), Color(red: 0.00, green: 0.80, blue: 1.00), Color(red: 0.25, green: 1.00, blue: 0.35),
            ]
        )
        .overlay {
            GeometryReader { proxy in
                let side = proxy.size.height
                Circle().fill(.white).frame(width: side * 0.34).position(x: proxy.size.width * 0.58, y: side * 0.30)
                Circle().fill(.black).frame(width: side * 0.22).position(x: proxy.size.width * 0.86, y: side * 0.72)
                Circle().fill(Color(red: 1, green: 0.95, blue: 0)).frame(width: side * 0.16).position(x: proxy.size.width * 0.42, y: side * 0.80)
            }
        }
        .clipped()
    }
}
