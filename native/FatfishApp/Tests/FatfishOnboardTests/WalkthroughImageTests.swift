import CoreGraphics
import Foundation
import Testing

@testable import FatfishOnboard

@Suite struct WalkthroughImageTests {
    @Test func onlyDecodesBoundedPNGsInMemory() async throws {
        let pixels = try #require(CGContext(data: nil, width: 120, height: 80, bitsPerComponent: 8, bytesPerRow: 0,
                                         space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        let image = try #require(pixels.makeImage())
        let png = try #require(OnboardFrameEncoder.png(image)?.data)
        let decoded = await WalkthroughImage.decode(png)
        #expect(decoded?.width == 120 && decoded?.height == 80)
        #expect(await WalkthroughImage.decode(png.prefix(8)) == nil)
        #expect(await WalkthroughImage.decode(Data("not pixels".utf8)) == nil)
        var tooBig = png
        tooBig.append(Data(count: OnboardFrameEncoder.maxPngBytes))
        #expect(await WalkthroughImage.decode(tooBig) == nil)
    }
}
