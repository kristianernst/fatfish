import Foundation

/// A small bounded least-recently-used cache. Capacity is clamped to at least 1.
public struct BoundedLRU<Key: Hashable, Value> {
    public let capacity: Int
    private var values: [Key: Value] = [:]
    private var order: [Key] = []

    public init(capacity: Int) {
        self.capacity = max(1, capacity)
    }

    public var count: Int { order.count }
    public var isEmpty: Bool { order.isEmpty }
    public var storage: [Key: Value] { values }

    /// Reads the value for `key` without updating recency order.
    public subscript(key: Key) -> Value? {
        values[key]
    }

    /// Marks `key` as most recently used if present, returning its value.
    @discardableResult
    public mutating func touch(_ key: Key) -> Value? {
        guard let value = values[key] else { return nil }
        moveToEnd(key)
        return value
    }

    /// Inserts or updates `value` for `key`, marking it most recently used and returning any evicted keys.
    @discardableResult
    public mutating func insert(_ value: Value, for key: Key) -> [Key] {
        values[key] = value
        moveToEnd(key)
        return evictOverflow()
    }

    public mutating func removeAll() {
        values.removeAll()
        order.removeAll()
    }

    private mutating func moveToEnd(_ key: Key) {
        if let index = order.firstIndex(of: key) {
            order.remove(at: index)
        }
        order.append(key)
    }

    private mutating func evictOverflow() -> [Key] {
        guard order.count > capacity else { return [] }
        let overflow = order.count - capacity
        let evicted = Array(order.prefix(overflow))
        order.removeFirst(overflow)
        for key in evicted {
            values.removeValue(forKey: key)
        }
        return evicted
    }
}

extension BoundedLRU: Sendable where Key: Sendable, Value: Sendable {}
