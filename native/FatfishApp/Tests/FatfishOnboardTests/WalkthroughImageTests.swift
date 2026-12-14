import CoreGraphics
import Foundation
import Testing

@testable import FatfishOnboard

@Suite struct WalkthroughImageTests {
    @Test(arguments: [false, true])
    func downsamplingPreservesClickGeometryAndBindsZoomToTheSelectedPNG(portrait: Bool) async throws {
        let w = portrait ? 980 : 1568
        let h = portrait ? 1568 : 980
        let pixels = try #require(CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                                          space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        let original = try #require(pixels.makeImage())
        let png = try #require(OnboardFrameEncoder.png(original)?.data)
        let small = await WalkthroughImage.thumbnail(png)
        let thumb = try #require(small)
        #expect(thumb.sourceWidth == w && thumb.sourceHeight == h)
        #expect(thumb.needsLargerImage)
        #expect(thumb.image.width == (portrait ? 450 : 720))
        #expect(thumb.image.height == (portrait ? 720 : 450))
        let large = await thumb.enlarged(from: png)
        let full = try #require(large)
        #expect(full.width == w && full.height == h)
        #expect(thumb.image.bytesPerRow * thumb.image.height < full.bytesPerRow * full.height / 4)
        pixels.setFillColor(red: 0, green: 0.25, blue: 1, alpha: 1)
        pixels.fill(CGRect(x: 0, y: 0, width: 40, height: 40))
        let changed = try #require(pixels.makeImage())
        let replacement = try #require(OnboardFrameEncoder.png(changed)?.data)
        #expect(await thumb.enlarged(from: replacement) == nil)
    }

    @Test func onlyDecodesBoundedPNGsInMemory() async throws {
        let pixels = try #require(CGContext(data: nil, width: 120, height: 80, bitsPerComponent: 8, bytesPerRow: 0,
                                         space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        let image = try #require(pixels.makeImage())
        let png = try #require(OnboardFrameEncoder.png(image)?.data)
        let decoded = await WalkthroughImage.decode(png)
        #expect(decoded?.width == 120 && decoded?.height == 80)
        let small = await WalkthroughImage.thumbnail(png)
        #expect(small?.needsLargerImage == false)
        #expect(await WalkthroughImage.thumbnail(png.prefix(8)) == nil)
        #expect(await WalkthroughImage.decode(png.prefix(8)) == nil)
        #expect(await WalkthroughImage.decode(Data("not pixels".utf8)) == nil)
        var tooBig = png
        tooBig.append(Data(count: OnboardFrameEncoder.maxPngBytes))
        #expect(await WalkthroughImage.decode(tooBig) == nil)
    }
}
