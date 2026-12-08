import Testing

@testable import FatfishCore

@Suite struct BoundedLRUTests {
    @Test func evictsOldestPastCapacity() {
        var cache = BoundedLRU<String, Int>(capacity: 3)
        #expect(cache.isEmpty)
        #expect(cache.insert(1, for: "a").isEmpty)
        #expect(cache.insert(2, for: "b").isEmpty)
        #expect(cache.insert(3, for: "c").isEmpty)
        #expect(cache.count == 3)

        #expect(cache.insert(4, for: "d") == ["a"])
        #expect(cache["a"] == nil)
        #expect(cache["b"] == 2)
        #expect(cache["c"] == 3)
        #expect(cache["d"] == 4)
    }

    @Test func touchPromotesEntryToMostRecentlyUsed() {
        var cache = BoundedLRU<String, Int>(capacity: 3)
        cache.insert(1, for: "a")
        cache.insert(2, for: "b")
        cache.insert(3, for: "c")

        #expect(cache.touch("a") == 1)
        #expect(cache.touch("missing") == nil)

        #expect(cache.insert(4, for: "d") == ["b"])
        #expect(cache["a"] == 1)
        #expect(cache["b"] == nil)
        #expect(cache["c"] == 3)
        #expect(cache["d"] == 4)
    }

    @Test func updatingExistingKeyRefreshesOrderWithoutEvicting() {
        var cache = BoundedLRU<String, Int>(capacity: 2)
        cache.insert(1, for: "a")
        cache.insert(2, for: "b")

        #expect(cache.insert(10, for: "a").isEmpty)
        #expect(cache.insert(3, for: "c") == ["b"])
        #expect(cache.storage == ["a": 10, "c": 3])
    }

    @Test func capacityOneAndNonPositiveClamp() {
        var single = BoundedLRU<String, Int>(capacity: 1)
        #expect(single.capacity == 1)
        #expect(single.insert(1, for: "a").isEmpty)
        #expect(single.insert(2, for: "b") == ["a"])
        #expect(single.storage == ["b": 2])

        var clamped = BoundedLRU<String, Int>(capacity: 0)
        #expect(clamped.capacity == 1)
        clamped.insert(1, for: "x")
        #expect(clamped.insert(2, for: "y") == ["x"])
        clamped.removeAll()
        #expect(clamped.isEmpty)
        #expect(clamped.storage.isEmpty)
    }

    @Test func supportsOptionalValuesForBoundedMissTracking() {
        var cache = BoundedLRU<String, Int?>(capacity: 2)
        cache.insert(nil, for: "miss")
        cache.insert(1, for: "hit")
        // Touching a stored nil entry promotes it just like a non-nil entry.
        #expect(cache.touch("miss") != nil)
        #expect(cache.insert(2, for: "other") == ["hit"])
        #expect(cache["miss"] != nil)
        #expect(cache["hit"] == nil)
    }
}
