// Full-screen system AVPlayerViewController driven by the core's PlaybackHandle:
// PlaybackInfo → direct MP4 or HLS, resume seek, track picks, skip intro/credits + Up Next
// countdown, next-episode autoplay in the same controller, Now Playing and remote commands.
// Presented full screen with `present(_:animated:)`; AVKit supplies the transport controls and
// the close button, and the skip / Up Next controls live in AVKit's `contentOverlayView`.

import AVFoundation
import AVKit
import MediaPlayer
import UIKit
import SpliceCore

final class SplicePlayerViewController: AVPlayerViewController {
    private let sessionJSON: String
    private let itemID: String
    private let titleText: String
    private let subtitleText: String
    private let resume: Double

    private let avPlayer = AVPlayer()
    private var engine: PlaybackEngine?

    private var snapshotTimer: Timer?
    private var itemEndObserver: NSObjectProtocol?
    private var didPlayToEnd = false
    private var itemFailure: String?
    private var isClosing = false
    private var hasStartedEngine = false

    // Resume/skip seeks requested before the item is ready.
    private var pendingSeek: Double?
    private var playWhenReady = false
    private var seekInFlight = false

    // Now Playing
    private var currentTitle = ""
    private var currentSubtitle = ""
    private var artworkImage: UIImage?
    private var remoteTokens: [Any] = []

    // Overlay (AVKit contentOverlayView: between video and system controls)
    private let loadingIndicator = UIActivityIndicatorView(style: .large)
    private let loadingLabel = UILabel()
    private let skipButton = UIButton(type: .system)
    private let upNextCard = UIVisualEffectView(effect: UIBlurEffect(style: .systemThickMaterialDark))
    private let upNextTitle = UILabel()
    private let upNextDetail = UILabel()
    private let upNextProgress = UIProgressView(progressViewStyle: .default)
    private let upNextWatch = UIButton(type: .system)
    private var lastNowPlayingUpdate: CFTimeInterval = 0

    init(sessionJSON: String, itemID: String, title: String, subtitle: String, resume: Double) {
        self.sessionJSON = sessionJSON
        self.itemID = itemID
        self.titleText = title
        self.subtitleText = subtitle
        self.resume = resume
        super.init(nibName: nil, bundle: nil)
        modalPresentationStyle = .fullScreen
    }

    required init?(coder: NSCoder) { fatalError() }

    override var prefersStatusBarHidden: Bool { true }
    override var prefersHomeIndicatorAutoHidden: Bool { true }
    override var supportedInterfaceOrientations: UIInterfaceOrientationMask { .allButUpsideDown }

    // MARK: Lifecycle

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        configurePlayer()
        configureOverlay()
        configureAudioSession()
        configureRemoteCommands()
        showLoading("Preparing playback…")
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        startIfNeeded()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isBeingDismissed || isMovingFromParent || navigationController?.isBeingDismissed == true {
            cleanup(reportStop: true, completion: nil)
        }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        snapshotTimer?.invalidate()
        snapshotTimer = nil
    }

    deinit {
        snapshotTimer?.invalidate()
        if let itemEndObserver { NotificationCenter.default.removeObserver(itemEndObserver) }
        let center = MPRemoteCommandCenter.shared()
        for token in remoteTokens {
            center.playCommand.removeTarget(token)
            center.pauseCommand.removeTarget(token)
            center.togglePlayPauseCommand.removeTarget(token)
        }
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    // MARK: Setup

    private func configurePlayer() {
        avPlayer.automaticallyWaitsToMinimizeStalling = true
        self.player = avPlayer
        showsPlaybackControls = true
        allowsPictureInPicturePlayback = true
        videoGravity = .resizeAspect
        updatesNowPlayingInfoCenter = false
    }

    private func configureOverlay() {
        guard let overlay = contentOverlayView else { return }

        loadingIndicator.color = .white
        loadingIndicator.translatesAutoresizingMaskIntoConstraints = false
        loadingLabel.textColor = .label
        loadingLabel.font = Theme.font(.subheadline)
        loadingLabel.adjustsFontForContentSizeCategory = true
        loadingLabel.translatesAutoresizingMaskIntoConstraints = false
        overlay.addSubview(loadingIndicator)
        overlay.addSubview(loadingLabel)

        var skipConfig = UIButton.Configuration.filled()
        skipConfig.cornerStyle = .capsule
        skipConfig.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 18, bottom: 10, trailing: 18)
        skipButton.configuration = skipConfig
        skipButton.translatesAutoresizingMaskIntoConstraints = false
        skipButton.isHidden = true
        skipButton.accessibilityIdentifier = "player.skip"
        skipButton.accessibilityHint = "Skips this segment"
        skipButton.addTarget(self, action: #selector(skipTapped), for: .touchUpInside)
        overlay.addSubview(skipButton)

        upNextCard.layer.cornerRadius = 14
        upNextCard.layer.cornerCurve = .continuous
        upNextCard.clipsToBounds = true
        upNextCard.translatesAutoresizingMaskIntoConstraints = false
        upNextCard.isHidden = true
        upNextCard.accessibilityIdentifier = "player.upnext"
        overlay.addSubview(upNextCard)

        upNextTitle.text = "Next episode"
        Theme.styleLabel(upNextTitle, font: Theme.font(.subheadline, .semibold))
        upNextDetail.textColor = Theme.secondary
        upNextDetail.font = Theme.font(.footnote)
        upNextDetail.adjustsFontForContentSizeCategory = true
        upNextDetail.numberOfLines = 0
        upNextProgress.progressTintColor = Theme.accent
        upNextWatch.configuration = .plain()
        updateWatchCreditsTitle()
        upNextWatch.addTarget(self, action: #selector(watchCreditsTapped), for: .touchUpInside)
        upNextWatch.accessibilityIdentifier = "player.watchCredits"
        upNextWatch.accessibilityHint = "Dismisses the next episode card"

        let stack = UIStackView(arrangedSubviews: [upNextTitle, upNextDetail, upNextProgress, upNextWatch])
        stack.axis = .vertical
        stack.alignment = .fill
        stack.spacing = 8
        stack.setCustomSpacing(4, after: upNextTitle)
        stack.translatesAutoresizingMaskIntoConstraints = false
        upNextCard.contentView.addSubview(stack)

        NSLayoutConstraint.activate([
            loadingIndicator.centerXAnchor.constraint(equalTo: overlay.centerXAnchor),
            loadingIndicator.centerYAnchor.constraint(equalTo: overlay.centerYAnchor, constant: -20),
            loadingLabel.topAnchor.constraint(equalTo: loadingIndicator.bottomAnchor, constant: 10),
            loadingLabel.centerXAnchor.constraint(equalTo: overlay.centerXAnchor),

            skipButton.trailingAnchor.constraint(equalTo: overlay.safeAreaLayoutGuide.trailingAnchor, constant: -16),
            skipButton.bottomAnchor.constraint(equalTo: overlay.safeAreaLayoutGuide.bottomAnchor, constant: -92),

            upNextCard.trailingAnchor.constraint(equalTo: overlay.safeAreaLayoutGuide.trailingAnchor, constant: -16),
            upNextCard.bottomAnchor.constraint(equalTo: overlay.safeAreaLayoutGuide.bottomAnchor, constant: -92),
            upNextCard.widthAnchor.constraint(equalToConstant: 240),
            stack.topAnchor.constraint(equalTo: upNextCard.contentView.topAnchor, constant: 12),
            stack.leadingAnchor.constraint(equalTo: upNextCard.contentView.leadingAnchor, constant: 14),
            stack.trailingAnchor.constraint(equalTo: upNextCard.contentView.trailingAnchor, constant: -14),
            stack.bottomAnchor.constraint(equalTo: upNextCard.contentView.bottomAnchor, constant: -10),
        ])
    }

    private func updateWatchCreditsTitle() {
        var config = UIButton.Configuration.plain()
        config.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0)
        var title = AttributedString("Watch credits")
        title.font = Theme.font(.footnote, .medium)
        config.attributedTitle = title
        upNextWatch.configuration = config
        upNextWatch.contentHorizontalAlignment = .leading
    }

    private func configureAudioSession() {
        let session = AVAudioSession.sharedInstance()
        try? session.setCategory(.playback, mode: .moviePlayback)
        try? session.setActive(true)
    }

    private func configureRemoteCommands() {
        let center = MPRemoteCommandCenter.shared()
        center.playCommand.isEnabled = true
        center.pauseCommand.isEnabled = true
        center.togglePlayPauseCommand.isEnabled = true
        let play = center.playCommand.addTarget { [weak self] _ in
            self?.avPlayer.play()
            return .success
        }
        let pause = center.pauseCommand.addTarget { [weak self] _ in
            self?.avPlayer.pause()
            return .success
        }
        let toggle = center.togglePlayPauseCommand.addTarget { [weak self] _ in
            guard let self else { return .commandFailed }
            if self.avPlayer.timeControlStatus == .playing || self.avPlayer.rate > 0 {
                self.avPlayer.pause()
            } else {
                self.avPlayer.play()
            }
            return .success
        }
        remoteTokens = [play, pause, toggle]
    }

    // MARK: Engine

    private func startIfNeeded() {
        guard !hasStartedEngine else { return }
        hasStartedEngine = true
        let sessionJSON = self.sessionJSON
        let itemID = self.itemID
        let titleText = self.titleText
        let subtitleText = self.subtitleText
        let resume = self.resume

        Task { @MainActor in
            let options = await SpliceAPI.playbackOptions()
            do {
                let engine = try await CoreRunner.run {
                    try PlaybackEngine(
                        sessionJSON: sessionJSON,
                        itemID: itemID,
                        title: titleText,
                        subtitle: subtitleText,
                        resume: resume,
                        options: options
                    )
                }
                engine.onResult = { [weak self] result in self?.apply(result) }
                engine.onError = { [weak self] message in self?.handleFailure(message) }
                self.engine = engine
                engine.start()
                self.startSnapshotTimer()
            } catch {
                self.handleFailure((error as? CoreError)?.userMessage ?? error.localizedDescription)
            }
        }
    }

    private func startSnapshotTimer() {
        snapshotTimer?.invalidate()
        let timer = Timer(timeInterval: 0.25, repeats: true) { [weak self] _ in
            self?.pushSnapshot()
        }
        RunLoop.main.add(timer, forMode: .common)
        snapshotTimer = timer
    }

    private func buildSnapshot() -> PlayerSnapshotState {
        let current = avPlayer.currentTime().seconds
        let rawDuration = avPlayer.currentItem?.duration.seconds ?? 0
        let item = avPlayer.currentItem
        var error: String?
        if let itemFailure {
            error = itemFailure
        } else if let e = item?.error {
            error = e.localizedDescription
        } else if avPlayer.status == .failed {
            error = avPlayer.error?.localizedDescription ?? "Playback failed."
        }
        let ready = item?.status == .readyToPlay
        return PlayerSnapshotState(
            time: current.isFinite ? max(0, current) : 0,
            duration: rawDuration.isFinite ? max(0, rawDuration) : 0,
            paused: avPlayer.rate == 0,
            muted: avPlayer.isMuted,
            volume: Double(avPlayer.volume),
            rate: Double(avPlayer.rate > 0 ? avPlayer.rate : 1),
            ready: ready,
            ended: didPlayToEnd,
            closed: false,
            pip: false,
            error: error
        )
    }

    private func pushSnapshot() {
        let snap = buildSnapshot()
        engine?.updateSnapshot(snap)
        if let ready = pendingSeek, snap.ready, !seekInFlight {
            tryApplyPending()
        }
        let now = CACurrentMediaTime()
        if now - lastNowPlayingUpdate >= 1.0 {
            lastNowPlayingUpdate = now
            updateNowPlaying()
        }
    }

    // MARK: Applying tick results

    private func apply(_ result: TickResultRecord) {
        guard !isClosing else { return }
        if let failed = result.failed {
            handleFailure(failed)
            return
        }
        if let loading = result.loadingNext {
            showLoading("Loading \(loading.subtitle.isEmpty ? loading.title : loading.subtitle)…")
        }
        if let ready = result.ready {
            load(ready: ready)
        }
        for action in result.actions {
            perform(action)
        }
        updateSkipPrompt(result.skipPrompt)
        if result.closed && result.ready == nil {
            closeAndDismiss()
        }
    }

    private func perform(_ action: PlaybackActionRecord) {
        switch action {
        case .seek(let seconds):
            pendingSeek = max(0, seconds)
            tryApplyPending()
        case .play:
            playWhenReady = true
            tryApplyPending()
        case .pause:
            playWhenReady = false
            avPlayer.pause()
            updateNowPlaying()
        case .selectAudio(let index, let language, let title):
            _ = index
            selectMedia(characteristic: .audible, language: language, title: title)
        case .selectSubtitle(let index, let language, let title):
            _ = index
            selectMedia(characteristic: .legible, language: language, title: title)
        case .disableSubtitles:
            if let item = avPlayer.currentItem, let group = item.asset.mediaSelectionGroup(forMediaCharacteristic: .legible) {
                item.select(nil, in: group)
            }
        case .clearEnded:
            didPlayToEnd = false
        case .close:
            closeAndDismiss()
        }
    }

    private func tryApplyPending() {
        guard !seekInFlight else { return }
        if let seconds = pendingSeek, avPlayer.currentItem != nil {
            pendingSeek = nil
            seekInFlight = true
            let target = CMTime(seconds: seconds, preferredTimescale: 600)
            avPlayer.seek(to: target, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
                DispatchQueue.main.async {
                    self?.seekInFlight = false
                    self?.tryApplyPending()
                }
            }
            return
        }
        if playWhenReady, avPlayer.currentItem != nil, pendingSeek == nil {
            playWhenReady = false
            avPlayer.play()
            updateNowPlaying()
        }
    }

    private func selectMedia(characteristic: AVMediaCharacteristic, language: String?, title: String?) {
        guard let item = avPlayer.currentItem,
              let group = item.asset.mediaSelectionGroup(forMediaCharacteristic: characteristic) else { return }
        let options = group.options
        var match: AVMediaSelectionOption?
        if let title, !title.isEmpty {
            match = options.first { $0.displayName.caseInsensitiveCompare(title) == .orderedSame }
                ?? options.first { $0.displayName.localizedCaseInsensitiveContains(title) }
        }
        if match == nil, let language, !language.isEmpty {
            let short = String(language.prefix(2)).lowercased()
            match = options.first { option in
                if let code = option.locale?.languageCode?.lowercased(), code.hasPrefix(short) { return true }
                if let tag = option.extendedLanguageTag?.lowercased(), tag.hasPrefix(short) { return true }
                return false
            }
        }
        if let match { item.select(match, in: group) }
    }

    private func load(ready: ReadyInfoRecord) {
        guard let url = URL(string: ready.url) else {
            handleFailure("The server returned an invalid stream address.")
            return
        }
        currentTitle = ready.title
        currentSubtitle = ready.subtitle

        if let old = itemEndObserver {
            NotificationCenter.default.removeObserver(old)
            itemEndObserver = nil
        }
        let asset = AVURLAsset(url: url)
        let item = AVPlayerItem(asset: asset)
        var metadata: [AVMetadataItem] = []
        let titleItem = AVMutableMetadataItem()
        titleItem.identifier = .commonIdentifierTitle
        titleItem.value = ready.title as NSString
        titleItem.extendedLanguageTag = "und"
        metadata.append(titleItem)
        if !ready.subtitle.isEmpty {
            let sub = AVMutableMetadataItem()
            sub.identifier = .commonIdentifierArtist
            sub.value = ready.subtitle as NSString
            sub.extendedLanguageTag = "und"
            metadata.append(sub)
        }
        if let artworkData = ready.artwork, let image = UIImage(data: artworkData) {
            artworkImage = image
            let art = AVMutableMetadataItem()
            art.identifier = .commonIdentifierArtwork
            art.value = artworkData as NSData
            art.extendedLanguageTag = "und"
            metadata.append(art)
        } else {
            artworkImage = nil
        }
        item.externalMetadata = metadata
        didPlayToEnd = false
        itemFailure = nil
        pendingSeek = nil
        seekInFlight = false
        playWhenReady = false
        hideLoading()
        avPlayer.replaceCurrentItem(with: item)
        itemEndObserver = NotificationCenter.default.addObserver(
            forName: .AVPlayerItemDidPlayToEndTime, object: item, queue: .main
        ) { [weak self] _ in
            self?.didPlayToEnd = true
        }
        updateNowPlaying()
    }

    // MARK: Skip prompt (system controls in AVKit's content overlay)

    private func updateSkipPrompt(_ prompt: SkipPromptRecord) {
        if prompt.countingDown {
            skipButton.isHidden = true
            upNextCard.isHidden = false
            let secs = prompt.countdown ?? 0
            upNextDetail.text = "Next episode in \(secs)s"
            upNextProgress.progress = Float(max(0, min(1, prompt.upNextLeft ?? 0)))
        } else if prompt.visible, let label = prompt.label {
            upNextCard.isHidden = true
            skipButton.isHidden = false
            var title = label
            if let countdown = prompt.countdown, countdown > 0 {
                title = "\(label) · \(countdown)s"
            }
            var config = skipButton.configuration ?? .filled()
            var attributed = AttributedString(title)
            attributed.font = Theme.font(.subheadline, .medium)
            config.attributedTitle = attributed
            skipButton.configuration = config
            skipButton.accessibilityLabel = title
        } else {
            skipButton.isHidden = true
            upNextCard.isHidden = true
        }
    }

    @objc private func skipTapped() {
        let snap = buildSnapshot()
        skipButton.isHidden = true
        engine?.skipPrompt(time: snap.time, duration: snap.duration) { [weak self] target in
            guard let self, let target, !self.isClosing else { return }
            let time = CMTime(seconds: max(0, target), preferredTimescale: 600)
            self.avPlayer.seek(to: time, toleranceBefore: .zero, toleranceAfter: .zero) { _ in }
        }
    }

    @objc private func watchCreditsTapped() {
        upNextCard.isHidden = true
        engine?.dismissCredits()
    }

    // MARK: Loading / closing / errors

    private func showLoading(_ text: String) {
        loadingLabel.text = text
        loadingIndicator.isHidden = false
        loadingIndicator.startAnimating()
    }

    private func hideLoading() {
        loadingIndicator.stopAnimating()
        loadingIndicator.isHidden = true
        loadingLabel.isHidden = true
    }

    private func closeAndDismiss() {
        guard !isClosing else { return }
        isClosing = true
        cleanup(reportStop: true) { [weak self] in
            self?.dismiss(animated: true)
        }
    }

    /// Stops the engine (Sends Stopped / stops the HLS transcode once), clears Now Playing and
    /// deactivates the audio session. Safe to call from the system close button path too.
    private func cleanup(reportStop: Bool, completion: (() -> Void)?) {
        snapshotTimer?.invalidate()
        snapshotTimer = nil
        skipButton.isHidden = true
        upNextCard.isHidden = true
        avPlayer.pause()
        let finish = { [weak self] in
            MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
            DispatchQueue.main.async { completion?() }
        }
        if isClosing, engine == nil {
            finish()
            return
        }
        isClosing = true
        let snap = buildSnapshotRecord()
        if let engine {
            engine.stop(snapshot: reportStop ? snap : nil, completion: finish)
        } else {
            finish()
        }
    }

    private func buildSnapshotRecord() -> PlayerSnapshotRecord {
        let s = buildSnapshot()
        return PlayerSnapshotRecord(
            time: s.time, duration: s.duration, paused: s.paused, muted: s.muted, volume: s.volume,
            rate: s.rate, ready: s.ready, ended: s.ended, closed: false, pip: s.pip, error: nil
        )
    }

    private func handleFailure(_ message: String) {
        guard !isClosing else { return }
        snapshotTimer?.invalidate()
        snapshotTimer = nil
        hideLoading()
        avPlayer.pause()
        isClosing = true
        engine?.stop(snapshot: nil) {}
        let alert = UIAlertController(title: "Couldn't Play", message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Close", style: .default) { [weak self] _ in
            MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
            self?.dismiss(animated: true)
        })
        present(alert, animated: true)
    }

    // MARK: Now Playing

    private func updateNowPlaying() {
        guard !isClosing else { return }
        let snap = buildSnapshot()
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: currentTitle.isEmpty ? titleText : currentTitle,
            MPMediaItemPropertyArtist: currentSubtitle.isEmpty ? subtitleText : currentSubtitle,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: snap.time,
            MPNowPlayingInfoPropertyPlaybackRate: avPlayer.timeControlStatus == .playing ? 1.0 : 0.0,
        ]
        if snap.duration > 0 {
            info[MPMediaItemPropertyPlaybackDuration] = snap.duration
        }
        if let artworkImage {
            info[MPMediaItemPropertyArtwork] = MPMediaItemArtwork(boundsSize: artworkImage.size) { _ in artworkImage }
        }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info
    }
}
