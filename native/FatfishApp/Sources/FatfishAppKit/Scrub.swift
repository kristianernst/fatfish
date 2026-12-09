import Darwin
import Foundation
import os

/// Zeroizes `count` bytes starting at `pointer` via `memset_s` (guaranteed not to be
/// dead-store-eliminated by the optimizer).
func scrubRawBytes(_ pointer: UnsafeMutableRawPointer?, count: Int) {
    guard let pointer, count > 0 else { return }
    _ = Darwin.memset_s(pointer, count, 0, count)
}

/// Zeroizes a byte array's backing storage in place.
func scrubBytes(_ bytes: inout [UInt8]) {
    bytes.withUnsafeMutableBytes { raw in
        scrubRawBytes(raw.baseAddress, count: raw.count)
    }
}

/// Zeroizes a uniquely-owned `Data` buffer in place.
func scrubData(_ data: inout Data) {
    data.withUnsafeMutableBytes { raw in
        scrubRawBytes(raw.baseAddress, count: raw.count)
    }
}

/// Zeroizes an `NSMutableData` buffer in place and clears its length.
func scrubMutableData(_ data: NSMutableData) {
    if data.length > 0 {
        scrubRawBytes(data.mutableBytes, count: data.length)
    }
    data.length = 0
}

/// Single-owner reference-backed byte buffer whose backing heap allocation is never duplicated by
/// Copy-on-Write and is always zeroized in place via `memset_s` on explicit `scrub()` or `deinit`.
final class ScrubbedData: Sendable {
    private struct Storage: @unchecked Sendable {
        var pointer: UnsafeMutablePointer<UInt8>?
        var count: Int
        var isScrubbed: Bool
    }

    private let state: OSAllocatedUnfairLock<Storage>

    /// Allocates a buffer of `byteCount` zero-initialized bytes and populates it via `fill`.
    init(byteCount: Int, fill: (UnsafeMutableRawBufferPointer) -> Void) {
        let clamped = max(0, byteCount)
        let pointer: UnsafeMutablePointer<UInt8>?
        if clamped > 0 {
            let allocated = UnsafeMutablePointer<UInt8>.allocate(capacity: clamped)
            allocated.initialize(repeating: 0, count: clamped)
            fill(UnsafeMutableRawBufferPointer(start: allocated, count: clamped))
            pointer = allocated
        } else {
            pointer = nil
        }
        state = OSAllocatedUnfairLock(
            initialState: Storage(pointer: pointer, count: clamped, isScrubbed: clamped == 0)
        )
    }

    /// Copies bytes from `data` into a CoW-free backing allocation.
    convenience init(copying data: Data) {
        self.init(byteCount: data.count) { dst in
            guard let base = dst.baseAddress, !data.isEmpty else { return }
            data.copyBytes(to: base.assumingMemoryBound(to: UInt8.self), count: dst.count)
        }
    }

    /// Copies bytes from `data` into a CoW-free backing allocation and scrubs `data` in place.
    convenience init(consuming data: inout Data) {
        self.init(copying: data)
        scrubData(&data)
        data = Data()
    }

    deinit {
        state.withLock { storage in
            Self.zeroAndDeallocate(&storage)
        }
    }

    var count: Int {
        state.withLock { $0.isScrubbed ? 0 : $0.count }
    }

    var isEmpty: Bool { count == 0 }

    /// Runs `body` with read-only access to the exact backing buffer without copying.
    func withUnsafeBytes<R>(_ body: (UnsafeRawBufferPointer) throws -> R) rethrows -> R {
        try state.withLockUnchecked { storage in
            guard !storage.isScrubbed, let pointer = storage.pointer, storage.count > 0 else {
                return try body(UnsafeRawBufferPointer(start: nil, count: 0))
            }
            return try body(UnsafeRawBufferPointer(start: pointer, count: storage.count))
        }
    }

    /// Base64-encodes the backing buffer directly without copying the raw bytes and scrubs the
    /// intermediate base64 `Data` buffer before returning.
    func base64EncodedString() -> String {
        state.withLock { storage in
            guard !storage.isScrubbed, let pointer = storage.pointer, storage.count > 0 else {
                return ""
            }
            let noCopy = Data(bytesNoCopy: pointer, count: storage.count, deallocator: .none)
            var b64 = noCopy.base64EncodedData()
            defer { scrubData(&b64) }
            return String(decoding: b64, as: UTF8.self)
        }
    }

    /// Zeroizes the exact backing allocation in place via `memset_s`.
    func scrub() {
        state.withLock { storage in
            if let pointer = storage.pointer, storage.count > 0 {
                scrubRawBytes(pointer, count: storage.count)
            }
            storage.isScrubbed = true
        }
    }

    private static func zeroAndDeallocate(_ storage: inout Storage) {
        if let pointer = storage.pointer {
            if storage.count > 0 {
                scrubRawBytes(pointer, count: storage.count)
            }
            pointer.deinitialize(count: storage.count)
            pointer.deallocate()
            storage.pointer = nil
        }
        storage.count = 0
        storage.isScrubbed = true
    }
}
