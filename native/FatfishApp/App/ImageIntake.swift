import AppKit
import FatfishAppKit
import FatfishCore
import Foundation
import UniformTypeIdentifiers

/// Wave 8D user-provided image note intake (drag-and-drop, paste, and file picker).
/// Normalizes images via `ImageNormalizer`, encodes JSON payloads matching
/// `fatfish ingest --feeder note --image - --json`, and scrubs intermediate buffers in place.
enum ImageIntake {
    static let supportedContentTypes: [UTType] = [.png, .jpeg, .heic, .tiff, .webP, .image]
    static let dropContentTypes: [UTType] = [.fileURL, .png, .jpeg, .heic, .tiff, .webP, .image]
    static let pasteContentTypes: [UTType] = [.fileURL, .png, .jpeg, .heic, .tiff, .webP, .image]

    private static let preferredImageDataTypes: [UTType] = [.png, .heic, .jpeg, .webP, .tiff]
    private static let dropImageDataTypes: [UTType] = [.png, .heic, .jpeg, .webP, .tiff, .image]

    enum Source: Sendable {
        case fileURL(URL, displayName: String)
        case imageData(Data, displayName: String)
    }

    struct Attachment: Sendable {
        let displayName: String
        let normalized: NormalizedImage

        var dimensionLabel: String {
            "\(normalized.originalWidth) × \(normalized.originalHeight)"
        }

        func scrub() {
            normalized.scrub()
        }
    }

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
        var b64 = pngData.base64EncodedData()
        defer { ImageNormalizer.scrub(&b64) }
        return encodeNotePayload(
            text: text,
            ref: ref,
            locator: locator,
            pngBase64: String(decoding: b64, as: UTF8.self),
            originalWidth: originalWidth,
            originalHeight: originalHeight,
            tiledDhash: tiledDhash,
            ocr: ocr
        )
    }

    static func encodeNotePayload(
        text: String?,
        ref: String? = nil,
        locator: String? = nil,
        normalized: NormalizedImage
    ) -> Data? {
        guard !normalized.isScrubbed else { return nil }
        return encodeNotePayload(
            text: text,
            ref: ref,
            locator: locator,
            pngBase64: normalized.pngBase64EncodedString(),
            originalWidth: UInt32(max(1, normalized.originalWidth)),
            originalHeight: UInt32(max(1, normalized.originalHeight)),
            tiledDhash: normalized.tiledDhash,
            ocr: normalized.ocr
        )
    }

    private static func encodeNotePayload(
        text: String?,
        ref: String?,
        locator: String?,
        pngBase64: String,
        originalWidth: UInt32?,
        originalHeight: UInt32?,
        tiledDhash: Data?,
        ocr: OCRResult
    ) -> Data? {
        guard !pngBase64.isEmpty else { return nil }
        let cleanedText: String? = if let text, !text.allSatisfy(\.isWhitespace) { text } else { nil }
        let payload = NotePayload(
            v: 1,
            text: cleanedText,
            ref: ref,
            locator: locator,
            image: ImagePayload(
                mimeType: "image/png",
                dataBase64: pngBase64,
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

    /// Returns `true` when `pasteboard` carries an image file URL or image data (and not a
    /// non-image file URL, spreadsheet tabular text, or plain text paired with a rendered image,
    /// so normal text `⌘V` paste stays untouched).
    static func pasteboardHasImage(_ pasteboard: NSPasteboard = .general) -> Bool {
        if let fileURLs = pasteboardFileURLs(from: pasteboard), !fileURLs.isEmpty {
            return fileURLs.contains(where: isSupportedImageFileURL)
        }
        guard let types = pasteboard.types, !types.isEmpty else { return false }
        if types.contains(.tabularText) { return false }
        if let text = pasteboard.string(forType: .string), !text.allSatisfy(\.isWhitespace) {
            return false
        }
        return preferredImageDataTypes.contains { type in
            types.contains(NSPasteboard.PasteboardType(type.identifier))
        }
    }

    /// Extracts an image file URL or raw image bytes from `pasteboard`, preferring image file
    /// URLs and lossless formats (PNG/HEIC/JPEG/WebP) over synthesized TIFFs.
    static func pasteboardImageSource(from pasteboard: NSPasteboard = .general) -> Source? {
        if let fileURLs = pasteboardFileURLs(from: pasteboard), !fileURLs.isEmpty {
            guard let imageURL = fileURLs.first(where: isSupportedImageFileURL) else {
                // Never fall through to Finder's generic document icon TIFF for non-image files.
                return nil
            }
            return .fileURL(imageURL, displayName: displayName(for: imageURL, fallback: "Pasted image"))
        }
        guard let types = pasteboard.types, !types.isEmpty else { return nil }
        if types.contains(.tabularText) { return nil }
        if let text = pasteboard.string(forType: .string), !text.allSatisfy(\.isWhitespace) {
            return nil
        }
        for type in preferredImageDataTypes {
            let pbType = NSPasteboard.PasteboardType(type.identifier)
            guard types.contains(pbType), let data = pasteboard.data(forType: pbType), !data.isEmpty else {
                continue
            }
            return .imageData(data, displayName: "Pasted image")
        }
        return nil
    }

    /// Starts asynchronous loading from the first dropped image or file-URL `NSItemProvider` off
    /// `@MainActor` and delivers the resulting `Source` to `completion`. Returns `true` if a
    /// supported provider was accepted.
    static func loadDropSource(
        from providers: [NSItemProvider],
        completion: @escaping @Sendable (Source?) -> Void
    ) -> Bool {
        if let fileProvider = providers.first(where: { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }) {
            let fallbackName = sanitizedSuggestedName(fileProvider.suggestedName, fallback: "Dropped image")
            fileProvider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                guard let url = extractFileURL(from: item) else {
                    completion(nil)
                    return
                }
                completion(.fileURL(url, displayName: displayName(for: url, fallback: fallbackName)))
            }
            return true
        }

        for provider in providers {
            guard let matchedType = dropImageDataTypes.first(where: { provider.hasItemConformingToTypeIdentifier($0.identifier) }) else {
                continue
            }
            let name = sanitizedSuggestedName(provider.suggestedName, fallback: "Dropped image")
            provider.loadDataRepresentation(forTypeIdentifier: matchedType.identifier) { data, _ in
                guard let data, !data.isEmpty else {
                    completion(nil)
                    return
                }
                completion(.imageData(data, displayName: name))
            }
            return true
        }
        return false
    }

    /// Normalizes a pasted, dropped, or picked image off `@MainActor` (stripping EXIF/GPS/ICC,
    /// white-flattening, downscaling to `<= 1568 px`, computing `TiledDhash`, and running Vision OCR).
    nonisolated static func normalize(source: Source) async throws(ImageNormalizerError) -> Attachment {
        switch source {
        case .fileURL(let url, let displayName):
            let normalized = try await ImageNormalizer.normalize(url: url)
            return Attachment(displayName: displayName, normalized: normalized)
        case .imageData(var data, let displayName):
            let normalized = try await ImageNormalizer.normalize(consuming: &data)
            return Attachment(displayName: displayName, normalized: normalized)
        }
    }

    /// Encodes the normalized image note payload, submits it to `model.saveImageNote(payload:)`,
    /// always scrubs the JSON stdin buffer in place, and scrubs the PNG buffer once stored.
    static func save(
        attachment: Attachment,
        caption: String,
        into model: AppModel
    ) async -> CaptureOutcome {
        guard var payload = encodeNotePayload(text: caption, normalized: attachment.normalized) else {
            return .failed("That image couldn't be prepared")
        }
        defer { ImageNormalizer.scrub(&payload) }
        let outcome = await model.saveImageNote(payload: payload)
        if outcome.isStored {
            attachment.scrub()
            return outcome
        }
        if outcome == .emptyWindow {
            return .failed("Add a short caption to save this picture")
        }
        return outcome
    }

    private static func pasteboardFileURLs(from pasteboard: NSPasteboard) -> [URL]? {
        pasteboard.readObjects(
            forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]
        ) as? [URL]
    }

    nonisolated static func isSupportedImageFileURL(_ url: URL) -> Bool {
        guard url.isFileURL, !url.pathExtension.isEmpty,
            let type = UTType(filenameExtension: url.pathExtension)
        else { return false }
        return type.conforms(to: .image) && !type.conforms(to: .svg)
    }

    private nonisolated static func extractFileURL(from item: (any NSSecureCoding)?) -> URL? {
        if let url = item as? URL, url.isFileURL {
            return url
        }
        if let data = item as? Data,
            let url = URL(dataRepresentation: data, relativeTo: nil),
            url.isFileURL
        {
            return url
        }
        if let raw = item as? String,
            let url = URL(string: raw),
            url.isFileURL
        {
            return url
        }
        return nil
    }

    private nonisolated static func displayName(for url: URL, fallback: String) -> String {
        let name = url.lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty ? fallback : name
    }

    private nonisolated static func sanitizedSuggestedName(_ name: String?, fallback: String) -> String {
        let trimmed = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? fallback : trimmed
    }
}
