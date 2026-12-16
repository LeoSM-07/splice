// Image loading pipeline: BlurHash placeholders (decoded by the core, cached), network + disk
// fetch through the core (`imageFetch`: core disk cache → HTTP), ImageIO downsampling off the
// main thread, an NSCache memory layer, request coalescing and low-priority prefetching.
//
// Nothing here touches the main thread except the final completion hop; cells never do image
// or FFI work synchronously.

import UIKit
import ImageIO
import SpliceCore

final class ImageRequest {
    fileprivate let waiter: ImageWaiter
    fileprivate init(waiter: ImageWaiter) { self.waiter = waiter }
    /// Called on the main thread (UI code); stops the completion from being delivered.
    func cancel() { waiter.cancelled = true }
}

fileprivate final class ImageWaiter {
    let completion: (UIImage?, Bool) -> Void
    var cancelled = false
    init(completion: @escaping (UIImage?, Bool) -> Void) { self.completion = completion }
}

private final class InflightEntry {
    var waiters: [ImageWaiter] = []
    var running = false
}

final class ImagePipeline {
    static let shared = ImagePipeline()

    enum Priority { case visible, prefetch }

    private let memory = NSCache<NSString, UIImage>()
    private let blurMemory = NSCache<NSString, UIImage>()
    private let lock = NSLock()
    private var inflight: [String: InflightEntry] = [:]
    private var blurInflight: [String: [ImageWaiter]] = [:]
    private var pendingPrefetch = 0

    private let visibleQueue = DispatchQueue(label: "app.splice.images.visible", qos: .userInitiated, attributes: .concurrent)
    private let prefetchQueue = DispatchQueue(label: "app.splice.images.prefetch", qos: .utility, attributes: .concurrent)
    private let blurQueue = DispatchQueue(label: "app.splice.images.blur", qos: .utility)
    private let visibleSlots = DispatchSemaphore(value: 6)
    private let prefetchSlots = DispatchSemaphore(value: 2)
    private let maxPendingPrefetch = 36

    private let decodeLock = NSLock()
    private var _scale: CGFloat = 3

    /// Display scale used to turn point sizes into decode pixel sizes (set from the main screen).
    var scale: CGFloat {
        get { decodeLock.withLock { _scale } }
        set { decodeLock.withLock { _scale = newValue } }
    }

    init() {
        memory.totalCostLimit = 96 * 1024 * 1024
        memory.countLimit = 600
        blurMemory.countLimit = 200
    }

    // MARK: Keys & sizes

    func pixelSize(for pointSize: CGSize) -> CGSize {
        let s = scale
        return CGSize(width: max(1, ceil(pointSize.width * s)), height: max(1, ceil(pointSize.height * s)))
    }

    private func key(url: String, pointSize: CGSize) -> String {
        let p = pixelSize(for: pointSize)
        return "\(url)|\(Int(p.width))x\(Int(p.height))"
    }

    // MARK: Sync memory lookups (main thread, cheap)

    func memoryImage(url: String, pointSize: CGSize) -> UIImage? {
        memory.object(forKey: key(url: url, pointSize: pointSize) as NSString)
    }

    func blurhashImage(hash: String, size: CGSize) -> UIImage? {
        blurMemory.object(forKey: "\(hash)|\(Int(size.width))x\(Int(size.height))" as NSString)
    }

    // MARK: Loading

    /// Loads and downsamples `url` for a view of `pointSize` points. `completion` is called on
    /// the main thread with `fromMemory = true` when the image was already in the memory cache
    /// (so callers can skip the cross-fade).
    @discardableResult
    func load(
        url: String,
        pointSize: CGSize,
        priority: Priority = .visible,
        completion: @escaping (UIImage?, Bool) -> Void
    ) -> ImageRequest {
        let waiter = ImageWaiter(completion: completion)
        let request = ImageRequest(waiter: waiter)
        let pixel = pixelSize(for: pointSize)
        let cacheKey = "\(url)|\(Int(pixel.width))x\(Int(pixel.height))"
        let nsKey = cacheKey as NSString

        if let cached = memory.object(forKey: nsKey) {
            waiter.cancelled = true // no cancellation needed
            DispatchQueue.main.async { completion(cached, true) }
            return request
        }

        var startVisible = false
        var startPrefetch = false
        lock.withLock {
            if let entry = inflight[cacheKey] {
                entry.waiters.append(waiter)
            } else {
                let entry = InflightEntry()
                entry.waiters.append(waiter)
                entry.running = true
                inflight[cacheKey] = entry
                if priority == .visible {
                    startVisible = true
                } else {
                    pendingPrefetch += 1
                    startPrefetch = true
                }
            }
        }
        if startVisible {
            enqueue(key: cacheKey, url: url, pixel: pixel, queue: visibleQueue, slots: visibleSlots, prefetch: false)
        } else if startPrefetch {
            enqueue(key: cacheKey, url: url, pixel: pixel, queue: prefetchQueue, slots: prefetchSlots, prefetch: true)
        } else if priority == .visible {
            // A prefetch is already running for this key; ask it to finish as a normal load.
            // (Waiters are delivered either way when it completes.)
        }
        return request
    }

    /// Low-priority warming for prefetched cells: fetch + downsample + keep in memory, no callback.
    func prefetch(url: String, pointSize: CGSize) {
        let pixel = pixelSize(for: pointSize)
        let cacheKey = "\(url)|\(Int(pixel.width))x\(Int(pixel.height))"
        if memory.object(forKey: cacheKey as NSString) != nil { return }
        var start = false
        lock.withLock {
            if inflight[cacheKey] != nil { return }
            if pendingPrefetch >= maxPendingPrefetch { return }
            let entry = InflightEntry()
            entry.running = true
            inflight[cacheKey] = entry
            pendingPrefetch += 1
            start = true
        }
        if start {
            enqueue(key: cacheKey, url: url, pixel: pixel, queue: prefetchQueue, slots: prefetchSlots, prefetch: true)
        }
    }

    private func enqueue(key: String, url: String, pixel: CGSize, queue: DispatchQueue, slots: DispatchSemaphore, prefetch: Bool) {
        queue.async { [weak self] in
            guard let self else { return }
            slots.wait()
            defer { slots.signal() }
            let image = self.fetchAndDecode(url: url, pixel: pixel)
            self.lock.withLock {
                let entry = self.inflight.removeValue(forKey: key)
                if prefetch { self.pendingPrefetch = max(0, self.pendingPrefetch - 1) }
                if let entry {
                    if let image {
                        self.memory.setObject(image, forKey: key as NSString, cost: image.memoryCost)
                    }
                    guard !entry.waiters.isEmpty else { return }
                    DispatchQueue.main.async {
                        for waiter in entry.waiters where !waiter.cancelled {
                            waiter.completion(image, false)
                        }
                    }
                }
            }
        }
    }

    private func fetchAndDecode(url: String, pixel: CGSize) -> UIImage? {
        let data: Data?
        do {
            data = try imageFetch(url: url)
        } catch {
            return nil
        }
        guard let data, !data.isEmpty else { return nil }
        return autoreleasepool {
            ImagePipeline.downsample(data: data, maxPixel: max(pixel.width, pixel.height))
        }
    }

    /// Downsample encoded image bytes to a thumbnail whose largest side is `maxPixel` (ImageIO,
    /// done off the main thread).
    static func downsample(data: Data, maxPixel: CGFloat) -> UIImage? {
        let sourceOptions = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithData(data as CFData, sourceOptions) else {
            return UIImage(data: data)
        }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: max(1, Int(maxPixel.rounded(.up))),
        ]
        guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            return UIImage(data: data)
        }
        return UIImage(cgImage: cg)
    }

    // MARK: BlurHash (decoded through the core)

    /// Decodes `hash` at `size` (px) through the core's BlurHash decoder and caches the result.
    @discardableResult
    func blurhash(hash: String, size: CGSize, completion: @escaping (UIImage?) -> Void) -> ImageRequest? {
        let w = max(1, Int(size.width.rounded()))
        let h = max(1, Int(size.height.rounded()))
        let key = "\(hash)|\(w)x\(h)"
        let waiter = ImageWaiter { image, _ in completion(image) }
        let request = ImageRequest(waiter: waiter)
        if let cached = blurMemory.object(forKey: key as NSString) {
            DispatchQueue.main.async { completion(cached) }
            return request
        }
        var start = false
        lock.withLock {
            if var list = blurInflight[key] {
                list.append(waiter)
                blurInflight[key] = list
            } else {
                blurInflight[key] = [waiter]
                start = true
            }
        }
        if start {
            blurQueue.async { [weak self] in
                guard let self else { return }
                let image = autoreleasepool { ImagePipeline.decodeBlurhash(hash: hash, width: w, height: h) }
                var waiters: [ImageWaiter] = []
                self.lock.withLock {
                    waiters = self.blurInflight.removeValue(forKey: key) ?? []
                    if let image { self.blurMemory.setObject(image, forKey: key as NSString) }
                }
                guard !waiters.isEmpty else { return }
                DispatchQueue.main.async {
                    for w in waiters where !w.cancelled { w.completion(image, false) }
                }
            }
        }
        return request
    }

    static func decodeBlurhash(hash: String, width: Int, height: Int) -> UIImage? {
        guard let data = try? blurhashDecode(hash: hash, width: UInt32(width), height: UInt32(height)),
              data.count >= width * height * 4,
              let provider = CGDataProvider(data: data as CFData) else {
            return nil
        }
        let bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue)
        guard let cg = CGImage(
            width: width,
            height: height,
            bitsPerComponent: 8,
            bitsPerPixel: 32,
            bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: bitmapInfo,
            provider: provider,
            decode: nil,
            shouldInterpolate: true,
            intent: .defaultIntent
        ) else {
            return nil
        }
        return UIImage(cgImage: cg)
    }

    // MARK: Memory

    func removeAllMemory() {
        memory.removeAllObjects()
        blurMemory.removeAllObjects()
    }
}

private extension UIImage {
    var memoryCost: Int {
        if let cg = cgImage {
            return cg.bytesPerRow * cg.height
        }
        return Int(size.width * size.height * scale * scale * 4)
    }
}

extension NSLock {
    @discardableResult
    func withLock<T>(_ body: () throws -> T) rethrows -> T {
        lock()
        defer { unlock() }
        return try body()
    }
}
