// Drives the core's `PlaybackHandle` off the main thread: polls preparation every 0.5 s,
// feeds it AVPlayer snapshots and reports results back on the main thread. Shared between
// iOS and (later) tvOS: the platform shell only owns the AVPlayer and its chrome.

import Foundation
import SpliceCore

struct PlayerSnapshotState {
    var time: Double = 0
    var duration: Double = 0
    var paused: Bool = true
    var muted: Bool = false
    var volume: Double = 1
    var rate: Double = 1
    var ready: Bool = false
    var ended: Bool = false
    var closed: Bool = false
    var pip: Bool = false
    var error: String?
}

final class PlaybackEngine {
    let handle: PlaybackHandle
    private let queue = DispatchQueue(label: "app.splice.playback", qos: .userInitiated)
    private var timer: DispatchSourceTimer?
    private let lock = NSLock()
    private var snapshot = PlayerSnapshotRecord(
        time: 0, duration: 0, paused: true, muted: false, volume: 1, rate: 1,
        ready: false, ended: false, closed: false, pip: false, error: nil
    )
    private var isStopped = false

    /// Called on the main thread for every tick result.
    var onResult: ((TickResultRecord) -> Void)?
    /// Called on the main thread when a tick throws.
    var onError: ((String) -> Void)?

    init(sessionJSON: String, itemID: String, title: String, subtitle: String, resume: Double, options: PlaybackOptionsRecord) throws {
        handle = try playbackStart(
            sessionJson: sessionJSON,
            itemId: itemID,
            title: title,
            subtitle: subtitle,
            resume: resume,
            options: options
        )
    }

    func start() {
        queue.async { [weak self] in
            guard let self, !self.isStopped else { return }
            do {
                let first = try self.handle.tick(snapshot: nil)
                self.deliver(first)
            } catch {
                self.fail(error)
                return
            }
            let t = DispatchSource.makeTimerSource(queue: self.queue)
            t.schedule(deadline: .now() + 0.5, repeating: 0.5, leeway: .milliseconds(40))
            t.setEventHandler { [weak self] in self?.poll() }
            self.timer = t
            t.resume()
        }
    }

    func updateSnapshot(_ state: PlayerSnapshotState) {
        lock.withLock {
            snapshot = PlayerSnapshotRecord(
                time: state.time,
                duration: state.duration,
                paused: state.paused,
                muted: state.muted,
                volume: state.volume,
                rate: state.rate,
                ready: state.ready,
                ended: state.ended,
                closed: state.closed,
                pip: state.pip,
                error: state.error
            )
        }
    }

    private func currentSnapshot() -> PlayerSnapshotRecord {
        lock.withLock { snapshot }
    }

    private func poll() {
        guard !isStopped else { return }
        let snap = currentSnapshot()
        do {
            let result = try handle.tick(snapshot: snap)
            deliver(result)
        } catch {
            fail(error)
        }
    }

    private func deliver(_ result: TickResultRecord) {
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.isStopped else { return }
            self.onResult?(result)
        }
    }

    private func fail(_ error: Error) {
        let message = (error as? CoreError)?.userMessage ?? error.localizedDescription
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.isStopped else { return }
            self.onError?(message)
        }
    }

    // MARK: User actions (all FFI off the main thread, completions on main)

    /// The user pressed Skip: resolves the seek target and returns it on the main thread.
    func skipPrompt(time: Double, duration: Double, completion: @escaping (Double?) -> Void) {
        queue.async { [weak self] in
            guard let self, !self.isStopped else { return }
            let target = self.handle.skipPromptAction(time: time, duration: duration)
            DispatchQueue.main.async { completion(target) }
        }
    }

    /// "Watch credits": dismiss the Up Next card and let the credits play.
    func dismissCredits() {
        queue.async { [weak self] in
            guard let self, !self.isStopped else { return }
            self.handle.dismissCredits()
        }
    }

    /// Sends the Stopped report / stops the HLS transcode once (safe to call from `stop`).
    func stop(snapshot: PlayerSnapshotRecord?, completion: @escaping () -> Void) {
        queue.async { [weak self] in
            guard let self else {
                DispatchQueue.main.async { completion() }
                return
            }
            guard !self.isStopped else {
                DispatchQueue.main.async { completion() }
                return
            }
            self.isStopped = true
            self.timer?.cancel()
            self.timer = nil
            let final = snapshot ?? self.currentSnapshot()
            _ = try? self.handle.stop(snapshot: final)
            DispatchQueue.main.async { completion() }
        }
    }
}
