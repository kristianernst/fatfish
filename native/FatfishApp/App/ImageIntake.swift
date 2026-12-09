import FatfishAppKit
import Foundation
import UniformTypeIdentifiers

/// Seam for Wave 8D user-provided image note intake (drag-and-drop, paste, and file picker).
/// Encodes JSON payloads matching `fatfish ingest --feeder note --image - --json`.
enum ImageIntake {
    static let supportedContentTypes: [UTType] = [.png, .jpeg, .heic, .tiff, .webP, .image]

    struct ImagePayload: Encodable, Equatable, Sendable {
        let mimeType: String
        let dataBase64: String
        let originalWidth: UInt32?
        let originalHeight: UInt32?
        let tiledDhashBase64: String?

        enum CodingKeys: String, CodingKey {
            case mimeType = "mime_type"
            case dataBase64 = "data_base64"
            case originalWidth = "original_width"
            case originalHeight = "original_height"
            case tiledDhashBase64 = "tiled_dhash_base64"
        }
    }

    struct NotePayload: Encodable, Equatable, Sendable {
        let v: Int
        let text: String?
        let ref: String?
        let locator: String?
        let image: ImagePayload
        let ocr: OCRResult
    }

    static func encodeNotePayload(
        text: String?,
        ref: String? = nil,
        locator: String? = nil,
        pngData: Data,
        originalWidth: UInt32? = nil,
        originalHeight: UInt32? = nil,
        tiledDhash: Data? = nil,
        ocr: OCRResult
    ) -> Data? {
        let payload = NotePayload(
            v: 1,
            text: text?.isEmpty == true ? nil : text,
            ref: ref,
            locator: locator,
            image: ImagePayload(
                mimeType: "image/png",
                dataBase64: pngData.base64EncodedString(),
                originalWidth: originalWidth,
                originalHeight: originalHeight,
                tiledDhashBase64: tiledDhash?.base64EncodedString()
            ),
            ocr: ocr
        )
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try? encoder.encode(payload)
    }
}
