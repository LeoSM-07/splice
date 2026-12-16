// Full-screen AVPlayerViewController wrapper driven by the core's PlaybackHandle:
// PlaybackInfo → direct MP4 or HLS, resume seek, track picks, skip intro/credits + Up Next
// countdown, next-episode autoplay in the same controller, Now Playing and remote commands.

import AVFoundation
import AVKit
import MediaPlayer
import UIKit
import SpliceCore

final class PlayerViewController: UIViewController, AVPlayerViewControllerDelegate {
    private let sessionJSON: String
    private let itemID: String
    private let titleText: String
    private let subtitleText: String
    private let resume: Double

    private let player = AVPlayer()
    private let playerVC = AVPlayerViewController()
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

    // Chrome
    private let closeButton = UIButton(type: .system)
    private let loadingCard = UIView()
    private let loadingSpinner = UIActivityIndicatorView(style: .medium)
    private let loadingLabel = UILabel()
    private let skipButton = UIButton(type: .system)
    private let upNextCard = UIView()
    private let upNextTitle = UILabel()
    private let upNextDetail = UILabel()
    private let upNextProgress = ProgressBarView()
    private let upNextWatch = UIButton(type: .system)
    private var lastPrompt: SkipPromptRecord?
    private var lastNowPlayingUpdate: CFTimeInterval = 0

    init(sessionJSON: String, itemID: String, title: String, subtitle: String, resume: Double) {
        self.sessionJSON = sessionJSON
        self.itemID = itemID
        self.titleText = title
        self.subtitleText = subtitle
        self.resume = resume
        super.init(nibName: nil, bundle: nil)
        modalPresentationStyle = .fullScreen
        modalTransitionStyle = .crossDissolve
        modalPresentationCapturesStatusBarAppearance = true
    }

    required init?(coder: NSCoder) { fatalError() }

    override var prefersStatusBarHidden: Bool { true }
    override var prefersHomeIndicatorAutoHidden: Bool { true }
    override var supportedInterfaceOrientations: UIInterfaceOrientationMask { .allButUpsideDown }
    override var preferredInterfaceOrientationForPresentation: UIInterfaceOrientation { .landscapeRight }

    // MARK: Lifecycle

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        configurePlayer()
        configureChrome()
        configureAudioSession()
        configureRemoteCommands()
        showLoading("Preparing playback…")
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        startIfNeeded()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        snapshotTimer?.invalidate()
        snapshotTimer = nil
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isBeingDismissed, !isClosing {
            closeAndDismiss()
        }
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
        player.automaticallyWaitsToMinimizeStalling = true
        addChild(playerVC)
        playerVC.view.frame = view.bounds
        playerVC.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(playerVC.view)
        playerVC.didMove(toParent: self)
        playerVC.player = player
        playerVC.showsPlaybackControls = true
        playerVC.allowsPictureInPicturePlayback = true
        playerVC.canStartPictureInPictureAutomaticallyFromInline = true
        playerVC.videoGravity = .resizeAspect
        playerVC.updatesNowPlayingInfoCenter = false
        playerVC.delegate = self
    }

    private func configureChrome() {
        closeButton.setImage(UIImage(systemName: "xmark", withConfiguration: UIImage.SymbolConfiguration(pointSize: 14, weight: .semibold)), for: .normal)
        closeButton.tintColor = .white
        closeButton.backgroundColor = UIColor(white: 0, alpha: 0.55)
        closeButton.layer.cornerRadius = 18
        closeButton.translatesAutoresizingMaskIntoConstraints = false
        closeButton.accessibilityLabel = "Close player"
        closeButton.accessibilityIdentifier = "player.close"
        closeButton.addTarget(self, action: #selector(closeTapped), for: .touchUpInside)
        view.addSubview(closeButton)

        loadingCard.backgroundColor = UIColor(white: 0.07, alpha: 0.86)
        loadingCard.layer.cornerRadius = 14
        loadingCard.layer.cornerCurve = .continuous
        loadingCard.translatesAutoresizingMaskIntoConstraints = false
        loadingCard.isAccessibilityElement = true
        loadingCard.accessibilityLabel = "Loading"
        loadingCard.accessibilityIdentifier = "player.loading"
        view.addSubview(loadingCard)

        loadingSpinner.color = .white
        loadingSpinner.translatesAutoresizingMaskIntoConstraints = false
        loadingLabel.textColor = Theme.text
        loadingLabel.font = Theme.font(14, .regular, textStyle: .subheadline)
        loadingLabel.translatesAutoresizingMaskIntoConstraints = false
        loadingCard.addSubview(loadingSpinner)
        loadingCard.addSubview(loadingLabel)

        skipButton.backgroundColor = Theme.accent
        skipButton.setTitleColor(.white, for: .normal)
        skipButton.titleLabel?.font = Theme.font(14, .medium, textStyle: .subheadline)
        skipButton.titleLabel?.adjustsFontForContentSizeCategory = true
        skipButton.contentEdgeInsets = UIEdgeInsets(top: 0, left: 18, bottom: 0, right: 18)
        skipButton.layer.cornerRadius = 20
        skipButton.layer.cornerCurve = .continuous
        skipButton.translatesAutoresizingMaskIntoConstraints = false
        skipButton.isHidden = true
        skipButton.accessibilityHint = "Skips this segment"
        skipButton.accessibilityIdentifier = "player.skip"
        skipButton.addTarget(self, action: #selector(skipTapped), for: .touchUpInside)
        view.addSubview(skipButton)

        upNextCard.backgroundColor = UIColor(hex: 0x161616, alpha: 0.94)
        upNextCard.layer.cornerRadius = 14
        upNextCard.layer.cornerCurve = .continuous
        upNextCard.layer.borderWidth = 1
        upNextCard.layer.borderColor = Theme.divider.cgColor
        upNextCard.translatesAutoresizingMaskIntoConstraints = false
        upNextCard.isHidden = true
        upNextCard.accessibilityIdentifier = "player.upnext"
        view.addSubview(upNextCard)

        upNextTitle.text = "Next episode"
        Theme.styleLabel(upNextTitle, font: Theme.font(14, .semibold, textStyle: .subheadline))
        upNextDetail.textColor = Theme.secondary
        upNextDetail.font = Theme.font(13, .regular, textStyle: .footnote)
        upNextDetail.adjustsFontForContentSizeCategory = true
        upNextProgress.translatesAutoresizingMaskIntoConstraints = false
        upNextProgress.heightAnchor.constraint(equalToConstant: 4).isActive = true
        upNextProgress.setProgress(0.02)

        upNextWatch.setTitle("Watch credits", for: .normal)
        upNextWatch.setTitleColor(Theme.accent, for: .normal)
        upNextWatch.titleLabel?.font = Theme.font(13, .medium, textStyle: .footnote)
        upNextWatch.contentHorizontalAlignment = .leading
        upNextWatch.addTarget(self, action: #selector(watchCreditsTapped), for: .touchUpInside)
        upNextWatch.accessibilityHint = "Dismisses the next episode card"
        upNextWatch.accessibilityIdentifier = "player.watchCredits"

        let stack = UIStackView(arrangedSubviews: [upNextTitle, upNextDetail, upNextProgress, upNextWatch])
        stack.axis = .vertical
        stack.alignment = .fill
        stack.spacing = 8
        stack.setCustomSpacing(4, after: upNextTitle)
        stack.translatesAutoresizingMaskIntoConstraints = false
        upNextCard.addSubview(stack)

        NSLayoutConstraint.activate([
            closeButton.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 6),
            closeButton.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor, constant: 12),
            closeButton.widthAnchor.constraint(equalToConstant: 36),
            closeButton.heightAnchor.constraint(equalToConstant: 36),

            loadingCard.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            loadingCard.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            loadingSpinner.leadingAnchor.constraint(equalTo: loadingCard.leadingAnchor, constant: 16),
            loadingSpinner.centerYAnchor.constraint(equalTo: loadingCard.centerYAnchor),
            loadingLabel.leadingAnchor.constraint(equalTo: loadingSpinner.trailingAnchor, constant: 10),
            loadingLabel.trailingAnchor.constraint(equalTo: loadingCard.trailingAnchor, constant: -18),
            loadingLabel.topAnchor.constraint(equalTo: loadingCard.topAnchor, constant: 14),
            loadingLabel.bottomAnchor.constraint(equalTo: loadingCard.bottomAnchor, constant: -14),

            skipButton.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -16),
            skipButton.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor, constant: -100),
            skipButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 40),

            upNextCard.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -16),
            upNextCard.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor, constant: -100),
            upNextCard.widthAnchor.constraint(equalToConstant: 236),
            stack.topAnchor.constraint(equalTo: upNextCard.topAnchor, constant: 12),
            stack.leadingAnchor.constraint(equalTo: upNextCard.leadingAnchor, constant: 14),
            stack.trailingAnchor.constraint(equalTo: upNextCard.trailingAnchor, constant: -14),
            stack.bottomAnchor.constraint(equalTo: upNextCard.bottomAnchor, constant: -10),
        ])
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
            self?.player.play()
            return .success
        }
        let pause = center.pauseCommand.addTarget { [weak self] _ in
            self?.player.pause()
            return .success
        }
        let toggle = center.togglePlayPauseCommand.addTarget { [weak self] _ in
            guard let self else { return .commandFailed }
            if self.player.timeControlStatus == .playing || self.player.rate > 0 {
                self.player.pause()
            } else {
                self.player.play()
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
        let current = player.currentTime().seconds
        let rawDuration = player.currentItem?.duration.seconds ?? 0
        let item = player.currentItem
        var error: String?
        if let itemFailure {
            error = itemFailure
        } else if let e = item?.error {
            error = e.localizedDescription
        } else if player.status == .failed {
            error = player.error?.localizedDescription ?? "Playback failed."
        }
        let ready = item?.status == .readyToPlay
        return PlayerSnapshotState(
            time: current.isFinite ? max(0, current) : 0,
            duration: rawDuration.isFinite ? max(0, rawDuration) : 0,
            paused: player.rate == 0,
            muted: player.isMuted,
            volume: Double(player.volume),
            rate: Double(player.rate > 0 ? player.rate : 1),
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
        // Refresh the Now Playing elapsed time about once a second.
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
            player.pause()
            updateNowPlaying()
        case .selectAudio(let index, let language, let title):
            _ = index
            selectMedia(characteristic: .audible, language: language, title: title)
        case .selectSubtitle(let index, let language, let title):
            _ = index
            selectMedia(characteristic: .legible, language: language, title: title)
        case .disableSubtitles:
            if let item = player.currentItem, let group = item.asset.mediaSelectionGroup(forMediaCharacteristic: .legible) {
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
        if let seconds = pendingSeek, player.currentItem != nil {
            pendingSeek = nil
            seekInFlight = true
            let target = CMTime(seconds: seconds, preferredTimescale: 600)
            player.seek(to: target, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
                DispatchQueue.main.async {
                    self?.seekInFlight = false
                    self?.tryApplyPending()
                }
            }
            return
        }
        if playWhenReady, player.currentItem != nil, pendingSeek == nil {
            playWhenReady = false
            player.play()
            updateNowPlaying()
        }
    }

    private func selectMedia(characteristic: AVMediaCharacteristic, language: String?, title: String?) {
        guard let item = player.currentItem,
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
        titleTextFallback(ready)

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
        player.replaceCurrentItem(with: item)
        itemEndObserver = NotificationCenter.default.addObserver(
            forName: .AVPlayerItemDidPlayToEndTime, object: item, queue: .main
        ) { [weak self] _ in
            self?.didPlayToEnd = true
        }
        updateNowPlaying()
    }

    private func titleTextFallback(_ ready: ReadyInfoRecord) {
        if currentTitle.isEmpty { currentTitle = ready.title }
        if currentSubtitle.isEmpty { currentSubtitle = ready.subtitle }
    }

    // MARK: Skip prompt

    private func updateSkipPrompt(_ prompt: SkipPromptRecord) {
        lastPrompt = prompt
        if prompt.countingDown {
            skipButton.isHidden = true
            upNextCard.isHidden = false
            let secs = prompt.countdown ?? 0
            upNextDetail.text = "Next episode in \(secs)s"
            upNextProgress.setProgress(Double(prompt.upNextLeft ?? 0))
        } else if prompt.visible, let label = prompt.label {
            upNextCard.isHidden = true
            skipButton.isHidden = false
            var title = label
            if let countdown = prompt.countdown, countdown > 0 {
                title = "\(label) · \(countdown)s"
            }
            skipButton.setTitle(title, for: .normal)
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
            self.player.seek(to: time, toleranceBefore: .zero, toleranceAfter: .zero) { _ in }
        }
    }

    @objc private func watchCreditsTapped() {
        upNextCard.isHidden = true
        engine?.dismissCredits()
    }

    // MARK: Loading / closing / errors

    private func showLoading(_ text: String) {
        loadingLabel.text = text
        loadingCard.isHidden = false
        loadingSpinner.startAnimating()
    }

    private func hideLoading() {
        loadingCard.isHidden = true
        loadingSpinner.stopAnimating()
    }

    @objc private func closeTapped() {
        closeAndDismiss()
    }

    private func closeAndDismiss() {
        guard !isClosing else { return }
        isClosing = true
        snapshotTimer?.invalidate()
        snapshotTimer = nil
        skipButton.isHidden = true
        upNextCard.isHidden = true
        player.pause()
        let snap = buildSnapshotRecord()
        let finish = { [weak self] in
            MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
            DispatchQueue.main.async {
                self?.dismiss(animated: true)
            }
        }
        if let engine {
            engine.stop(snapshot: snap, completion: finish)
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
        isClosing = true
        snapshotTimer?.invalidate()
        snapshotTimer = nil
        hideLoading()
        player.pause()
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
            MPNowPlayingInfoPropertyPlaybackRate: player.timeControlStatus == .playing ? 1.0 : 0.0,
        ]
        if snap.duration > 0 {
            info[MPMediaItemPropertyPlaybackDuration] = snap.duration
        }
        if let artworkImage {
            info[MPMediaItemPropertyArtwork] = MPMediaItemArtwork(boundsSize: artworkImage.size) { _ in artworkImage }
        }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info
    }

    // MARK: AVPlayerViewControllerDelegate

    func playerViewController(_ playerViewController: AVPlayerViewController, willBeginFullScreenPresentationWithAnimationCoordinator coordinator: UIViewControllerTransitionCoordinator) {}
}
