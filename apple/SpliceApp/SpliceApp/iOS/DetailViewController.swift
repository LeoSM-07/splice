// Detail page: backdrop + blurred poster hand-off, title/metadata/overview, Play/Resume,
// seasons picker and episode list for shows (tapping an episode plays it).
// Works as the destination of the shared-element zoom transition (`ZoomTransitionSource`).

import UIKit
import SpliceCore

final class DetailViewController: UIViewController {
    let itemID: String
    let initialKind: String
    let preferredSeasonID: String?
    let transitionItemID: String
    weak var sourceViewController: UIViewController?
    let posterCornerRadius: CGFloat = 10

    private let initialItem: Item?
    private let initialInfo: Info?

    // Header
    let posterImageView = FadeImageView()
    private let backdropContainer = UIView()
    private let backdropView = FadeImageView()
    private let scrollView = UIScrollView()
    private let contentView = UIView()

    // Texts + actions
    private let titleLabel = UILabel()
    private let metaLabel = UILabel()
    private let genresLabel = UILabel()
    private let overviewLabel = UILabel()
    private let actionsRow = UIStackView()
    private let playButton = PillButton(title: "Play", symbol: "play.fill", filled: true)
    private let startOverButton = PillButton(title: "Start Over", symbol: "arrow.counterclockwise", filled: false)

    // Series
    private let seasonsSection = UIStackView()
    private let seasonsHeading = UILabel()
    private let seasonScroll = UIScrollView()
    private let seasonChips = UIStackView()
    private let episodesStack = UIStackView()

    // State
    private var info: Info?
    private var seasons: [Season] = []
    private var episodes: [Episode] = []
    private var selectedSeasonID: String?
    private var infoTask: Task<Void, Never>?
    private var episodesTask: Task<Void, Never>?
    private var infoGeneration = 0
    private var episodesGeneration = 0
    private var lastBackdropWidth: CGFloat = 0

    init(
        itemID: String,
        kind: String,
        initialItem: Item?,
        sourceViewController: UIViewController?,
        preferredSeasonID: String? = nil
    ) {
        self.itemID = itemID
        self.initialKind = kind
        self.initialItem = initialItem
        self.sourceViewController = sourceViewController
        self.preferredSeasonID = preferredSeasonID
        self.transitionItemID = initialItem?.id ?? itemID
        self.initialInfo = DetailViewController.cachedInfo[itemID]
        super.init(nibName: nil, bundle: nil)
        hidesBottomBarWhenPushed = true
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Small in-memory cache of loaded info so reopening a detail page is instant.
    private static var cachedInfo: [String: Info] = [:]

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Theme.bg
        navigationItem.largeTitleDisplayMode = .never
        buildUI()
        populateFromInitial()
        setupEdgePan()
        load()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        Theme.applyTransparentNavigation(to: navigationController)
        navigationController?.interactivePopGestureRecognizer?.isEnabled = false
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        navigationController?.interactivePopGestureRecognizer?.isEnabled = false
        Theme.applyTransparentNavigation(to: navigationController)
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isMovingFromParent || navigationController?.topViewController !== self {
            Theme.applyDefaultNavigation(to: navigationController)
            navigationController?.interactivePopGestureRecognizer?.isEnabled = true
        }
    }

    override var supportedInterfaceOrientations: UIInterfaceOrientationMask { .portrait }

    // MARK: Build UI

    private func buildUI() {
        scrollView.contentInsetAdjustmentBehavior = .never
        scrollView.alwaysBounceVertical = true
        scrollView.showsVerticalScrollIndicator = true
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scrollView)

        contentView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.addSubview(contentView)

        backdropContainer.clipsToBounds = true
        backdropContainer.backgroundColor = Theme.skeleton
        backdropContainer.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(backdropContainer)

        backdropView.layer.cornerRadius = 0
        backdropView.translatesAutoresizingMaskIntoConstraints = false
        backdropContainer.addSubview(backdropView)

        let gradient = GradientOverlayView(
            colors: [UIColor(hex: 0x080808, alpha: 0).cgColor, UIColor(hex: 0x080808, alpha: 0.35).cgColor, Theme.bg.cgColor],
            locations: [0.25, 0.62, 1.0]
        )
        gradient.translatesAutoresizingMaskIntoConstraints = false
        backdropContainer.addSubview(gradient)

        posterImageView.layer.cornerRadius = posterCornerRadius
        posterImageView.layer.cornerCurve = .continuous
        posterImageView.translatesAutoresizingMaskIntoConstraints = false
        posterImageView.accessibilityLabel = "Poster"

        Theme.styleLabel(titleLabel, font: Theme.font(22, .bold, textStyle: .title2), lines: 2)
        Theme.styleLabel(metaLabel, font: Theme.font(13, .regular, textStyle: .footnote), color: Theme.secondary, lines: 2)
        Theme.styleLabel(genresLabel, font: Theme.font(12, .regular, textStyle: .caption1), color: Theme.tertiary, lines: 2)

        let textStack = UIStackView(arrangedSubviews: [titleLabel, metaLabel, genresLabel])
        textStack.axis = .vertical
        textStack.alignment = .fill
        textStack.spacing = 6
        textStack.setCustomSpacing(8, after: titleLabel)

        let headerRow = UIStackView(arrangedSubviews: [posterImageView, textStack])
        headerRow.axis = .horizontal
        headerRow.alignment = .top
        headerRow.spacing = 14
        headerRow.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(headerRow)

        Theme.styleLabel(overviewLabel, font: Theme.font(15, .regular, textStyle: .body), color: Theme.text.withAlphaComponent(0.86), lines: 0)
        overviewLabel.isHidden = true

        playButton.onTap = { [weak self] in self?.playPrimary() }
        playButton.accessibilityIdentifier = "detail.play"
        startOverButton.accessibilityIdentifier = "detail.startOver"
        scrollView.accessibilityIdentifier = "detail.scroll"
        startOverButton.onTap = { [weak self] in self?.playStartOver() }
        startOverButton.isHidden = true
        actionsRow.axis = .horizontal
        actionsRow.alignment = .fill
        actionsRow.distribution = .fillEqually
        actionsRow.spacing = 10
        actionsRow.addArrangedSubview(playButton)
        actionsRow.addArrangedSubview(startOverButton)
        actionsRow.isHidden = true

        Theme.styleLabel(seasonsHeading, font: Theme.font(18, .semibold, textStyle: .title3), lines: 1)
        seasonsHeading.text = "Seasons"
        seasonsHeading.accessibilityTraits = .header

        seasonScroll.showsHorizontalScrollIndicator = false
        seasonScroll.alwaysBounceHorizontal = true
        seasonScroll.translatesAutoresizingMaskIntoConstraints = false
        seasonChips.axis = .horizontal
        seasonChips.alignment = .center
        seasonChips.spacing = 8
        seasonChips.translatesAutoresizingMaskIntoConstraints = false
        seasonScroll.addSubview(seasonChips)
        NSLayoutConstraint.activate([
            seasonChips.topAnchor.constraint(equalTo: seasonScroll.contentLayoutGuide.topAnchor),
            seasonChips.bottomAnchor.constraint(equalTo: seasonScroll.contentLayoutGuide.bottomAnchor),
            seasonChips.leadingAnchor.constraint(equalTo: seasonScroll.contentLayoutGuide.leadingAnchor),
            seasonChips.trailingAnchor.constraint(equalTo: seasonScroll.contentLayoutGuide.trailingAnchor),
            seasonChips.heightAnchor.constraint(equalTo: seasonScroll.frameLayoutGuide.heightAnchor),
            seasonScroll.heightAnchor.constraint(equalToConstant: 38),
        ])

        seasonsSection.axis = .vertical
        seasonsSection.alignment = .fill
        seasonsSection.spacing = 8
        seasonsSection.addArrangedSubview(seasonsHeading)
        seasonsSection.addArrangedSubview(seasonScroll)
        seasonsSection.isHidden = true

        episodesStack.axis = .vertical
        episodesStack.alignment = .fill
        episodesStack.spacing = 12
        episodesStack.isHidden = true

        let bodyStack = UIStackView(arrangedSubviews: [actionsRow, overviewLabel, seasonsSection, episodesStack])
        bodyStack.axis = .vertical
        bodyStack.alignment = .fill
        bodyStack.spacing = 16
        bodyStack.setCustomSpacing(18, after: seasonsSection)
        bodyStack.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(bodyStack)

        NSLayoutConstraint.activate([
            scrollView.topAnchor.constraint(equalTo: view.topAnchor),
            scrollView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scrollView.bottomAnchor.constraint(equalTo: view.bottomAnchor),

            contentView.topAnchor.constraint(equalTo: scrollView.contentLayoutGuide.topAnchor),
            contentView.leadingAnchor.constraint(equalTo: scrollView.contentLayoutGuide.leadingAnchor),
            contentView.trailingAnchor.constraint(equalTo: scrollView.contentLayoutGuide.trailingAnchor),
            contentView.bottomAnchor.constraint(equalTo: scrollView.contentLayoutGuide.bottomAnchor),
            contentView.widthAnchor.constraint(equalTo: scrollView.frameLayoutGuide.widthAnchor),

            backdropContainer.topAnchor.constraint(equalTo: contentView.topAnchor),
            backdropContainer.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            backdropContainer.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            backdropContainer.heightAnchor.constraint(equalTo: contentView.widthAnchor, multiplier: 0.58),
            backdropView.topAnchor.constraint(equalTo: backdropContainer.topAnchor),
            backdropView.leadingAnchor.constraint(equalTo: backdropContainer.leadingAnchor),
            backdropView.trailingAnchor.constraint(equalTo: backdropContainer.trailingAnchor),
            backdropView.bottomAnchor.constraint(equalTo: backdropContainer.bottomAnchor),
            gradient.topAnchor.constraint(equalTo: backdropContainer.topAnchor),
            gradient.leadingAnchor.constraint(equalTo: backdropContainer.leadingAnchor),
            gradient.trailingAnchor.constraint(equalTo: backdropContainer.trailingAnchor),
            gradient.bottomAnchor.constraint(equalTo: backdropContainer.bottomAnchor),

            posterImageView.widthAnchor.constraint(equalToConstant: 118),
            posterImageView.heightAnchor.constraint(equalToConstant: 177),

            headerRow.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16),
            headerRow.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -16),
            headerRow.topAnchor.constraint(equalTo: backdropContainer.bottomAnchor, constant: -74),

            bodyStack.topAnchor.constraint(equalTo: headerRow.bottomAnchor, constant: 18),
            bodyStack.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16),
            bodyStack.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -16),
            bodyStack.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -36),
        ])
    }

    private func setupEdgePan() {
        let edge = UIScreenEdgePanGestureRecognizer(target: self, action: #selector(handleEdgePan(_:)))
        edge.edges = .left
        view.addGestureRecognizer(edge)
    }

    // MARK: Placeholder from the tapped card

    private func populateFromInitial() {
        let server = AppState.shared.server
        if let info = initialInfo {
            self.info = info
            apply(info: info, reloadImages: true)
        } else if let item = initialItem {
            titleLabel.text = item.title
            metaLabel.text = item.sub
            if let spec = MediaImage.poster(server: server, item: item) {
                posterImageView.setImage(spec, pointSize: CGSize(width: 118, height: 177), blurSize: CGSize(width: 32, height: 48))
            }
            if let ref = item.backdrop {
                let spec = ImageSpec(
                    url: MediaImage.url(server: server, kind: "Backdrop", ref: ref, width: 960, quality: 80),
                    hash: item.backdropHash
                )
                loadBackdrop(spec)
            }
        } else {
            titleLabel.text = ""
        }
    }

    private func loadBackdrop(_ spec: ImageSpec?) {
        let width = max(view.bounds.width, UIScreen.main.bounds.width, 320)
        backdropView.setImage(
            spec,
            pointSize: CGSize(width: width, height: ceil(width * 0.58)),
            blurSize: CGSize(width: 32, height: 18)
        )
    }

    // MARK: Loading

    private func load() {
        guard let sessionJSON = AppState.shared.sessionJSON else { return }
        infoGeneration += 1
        let generation = infoGeneration
        infoTask?.cancel()
        infoTask = Task { @MainActor [weak self] in
            do {
                let fetched = try await SpliceAPI.info(sessionJSON: sessionJSON, itemID: self?.itemID ?? "")
                guard let self, !Task.isCancelled, generation == self.infoGeneration else { return }
                DetailViewController.cachedInfo[self.itemID] = fetched
                self.info = fetched
                self.apply(info: fetched, reloadImages: true)
                if fetched.isSeries {
                    let seasons = try await SpliceAPI.seasons(sessionJSON: sessionJSON, seriesID: fetched.id)
                    guard !Task.isCancelled, generation == self.infoGeneration else { return }
                    self.seasons = seasons
                    self.buildSeasonChips()
                    let preferred = self.preferredSeasonID.flatMap { id in seasons.first(where: { $0.id == id })?.id }
                    if let seasonID = preferred ?? seasons.first?.id {
                        self.selectSeason(seasonID)
                    } else {
                        self.showEpisodesMessage("No episodes found.")
                    }
                }
            } catch {
                guard let self, !Task.isCancelled, generation == self.infoGeneration else { return }
                if self.info == nil {
                    let message = (error as? CoreError)?.userMessage ?? error.localizedDescription
                    self.showEpisodesMessage("\(message)\nTap to retry.", retry: true)
                }
            }
        }
    }

    private func apply(info: Info, reloadImages: Bool) {
        let server = AppState.shared.server
        titleLabel.text = info.title
        metaLabel.text = Self.metaLine(info)
        genresLabel.text = info.genres.joined(separator: " · ")
        genresLabel.isHidden = info.genres.isEmpty
        if info.overview.isEmpty {
            overviewLabel.isHidden = true
        } else {
            let paragraph = NSMutableParagraphStyle()
            paragraph.lineSpacing = 3
            overviewLabel.attributedText = NSAttributedString(
                string: info.overview,
                attributes: [.paragraphStyle: paragraph, .font: overviewLabel.font as Any, .foregroundColor: Theme.text.withAlphaComponent(0.86)]
            )
            overviewLabel.isHidden = false
        }
        if reloadImages {
            if let spec = MediaImage.poster(server: server, info: info) {
                posterImageView.setImage(spec, pointSize: CGSize(width: 118, height: 177), blurSize: CGSize(width: 32, height: 48))
            }
            loadBackdrop(MediaImage.backdrop(server: server, info: info))
        }
        actionsRow.isHidden = false
        if info.isSeries {
            seasonsSection.isHidden = false
            episodesStack.isHidden = false
        } else {
            seasonsSection.isHidden = true
            episodesStack.isHidden = true
        }
        updateActionButtons()
    }

    private static func metaLine(_ info: Info) -> String {
        var parts: [String] = []
        if !info.year.isEmpty { parts.append(info.year) }
        if let runtime = info.runtime, !runtime.isEmpty { parts.append(runtime) }
        if let rating = info.rating, !rating.isEmpty { parts.append(rating) }
        if let score = info.score, score > 0 {
            parts.append(String(format: "★ %.1f", score))
        }
        return parts.joined(separator: " · ")
    }

    private func updateActionButtons() {
        guard let info else { return }
        if info.isSeries {
            let resumeEpisode = episodes.first(where: { $0.resume > 1 })
            playButton.setTitle(resumeEpisode != nil ? "Resume" : "Play", symbol: "play.fill")
            startOverButton.isHidden = (resumeEpisode == nil)
            startOverButton.setTitle("Start Over", symbol: "arrow.counterclockwise")
        } else {
            playButton.setTitle(Format.resumeTitle(info.resume), symbol: "play.fill")
            startOverButton.isHidden = info.resume <= 1
            startOverButton.setTitle("Start Over", symbol: "arrow.counterclockwise")
        }
    }

    // MARK: Seasons + episodes

    private func buildSeasonChips() {
        seasonChips.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for season in seasons {
            let chip = SeasonChip(title: season.name)
            chip.accessibilityIdentifier = "season.\(season.id)"
            chip.isSelected = season.id == selectedSeasonID
            chip.addAction(UIAction { [weak self] _ in self?.selectSeason(season.id) }, for: .touchUpInside)
            seasonChips.addArrangedSubview(chip)
        }
    }

    private func updateSeasonChips() {
        for (index, view) in seasonChips.arrangedSubviews.enumerated() {
            guard index < seasons.count, let chip = view as? SeasonChip else { continue }
            chip.isSelected = seasons[index].id == selectedSeasonID
        }
    }

    private func selectSeason(_ seasonID: String) {
        guard let sessionJSON = AppState.shared.sessionJSON, let seriesID = info?.id ?? (initialKind == "Series" ? itemID : nil) else { return }
        selectedSeasonID = seasonID
        updateSeasonChips()
        episodesTask?.cancel()
        episodesGeneration += 1
        let generation = episodesGeneration
        episodes = []
        updateActionButtons()
        showEpisodesSpinner()
        episodesTask = Task { @MainActor [weak self] in
            do {
                let fetched = try await SpliceAPI.episodes(sessionJSON: sessionJSON, seriesID: seriesID, seasonID: seasonID)
                guard let self, !Task.isCancelled, generation == self.episodesGeneration, self.selectedSeasonID == seasonID else { return }
                self.episodes = fetched
                self.rebuildEpisodeRows()
                self.updateActionButtons()
            } catch {
                guard let self, !Task.isCancelled, generation == self.episodesGeneration else { return }
                let message = (error as? CoreError)?.userMessage ?? error.localizedDescription
                self.showEpisodesMessage("Couldn't load episodes: \(message)", retry: true)
            }
        }
    }

    private func retryEpisodes() {
        if let seasonID = selectedSeasonID {
            selectSeason(seasonID)
        }
    }

    private func showEpisodesSpinner() {
        episodesStack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        let spinner = UIActivityIndicatorView(style: .medium)
        spinner.startAnimating()
        let label = UILabel()
        label.text = "Loading episodes…"
        Theme.styleLabel(label, font: Theme.font(14, .regular, textStyle: .subheadline), color: Theme.secondary)
        let row = UIStackView(arrangedSubviews: [spinner, label])
        row.axis = .horizontal
        row.spacing = 10
        row.alignment = .center
        episodesStack.addArrangedSubview(row)
    }

    private func showEpisodesMessage(_ message: String, retry: Bool = false) {
        episodesStack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        let label = UILabel()
        label.text = message
        Theme.styleLabel(label, font: Theme.font(14, .regular, textStyle: .subheadline), color: Theme.secondary, lines: 0)
        episodesStack.addArrangedSubview(label)
        if retry {
            let button = UIButton(type: .system)
            button.setTitle("Retry", for: .normal)
            button.setTitleColor(Theme.accent, for: .normal)
            button.titleLabel?.font = Theme.font(15, .medium, textStyle: .body)
            button.contentHorizontalAlignment = .leading
            button.addAction(UIAction { [weak self] _ in self?.retryEpisodes() }, for: .touchUpInside)
            episodesStack.addArrangedSubview(button)
        }
    }

    private func rebuildEpisodeRows() {
        episodesStack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        guard !episodes.isEmpty else {
            let label = UILabel()
            label.text = "No episodes in this season."
            Theme.styleLabel(label, font: Theme.font(14, .regular, textStyle: .subheadline), color: Theme.secondary, lines: 0)
            episodesStack.addArrangedSubview(label)
            return
        }
        let server = AppState.shared.server
        for episode in episodes {
            let row = EpisodeRowView(episode: episode, server: server)
            row.onTap = { [weak self] in self?.play(episode: episode, startOver: false) }
            episodesStack.addArrangedSubview(row)
        }
    }

    // MARK: Playback

    private func movieSubtitle(_ info: Info) -> String {
        [info.year, info.runtime].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    private func episodeLine(_ episode: Episode) -> String {
        [episode.codeLabel, episode.title].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    private func play(episode: Episode, startOver: Bool) {
        let seriesTitle = info?.title ?? initialItem?.title ?? ""
        let resume = startOver ? 0 : max(0, episode.resume)
        play(itemID: episode.id, title: seriesTitle, subtitle: episodeLine(episode), resume: resume)
    }

    private func playPrimary() {
        guard let info else { return }
        if info.isSeries {
            if let episode = episodes.first(where: { $0.resume > 1 }) ?? episodes.first {
                play(episode: episode, startOver: false)
            } else {
                playFirstEpisodeFromServer(startOver: false)
            }
        } else {
            play(itemID: info.id, title: info.title, subtitle: movieSubtitle(info), resume: max(0, info.resume))
        }
    }

    private func playStartOver() {
        guard let info else { return }
        if info.isSeries {
            if let episode = episodes.first {
                play(episode: episode, startOver: true)
            } else {
                playFirstEpisodeFromServer(startOver: true)
            }
        } else {
            play(itemID: info.id, title: info.title, subtitle: movieSubtitle(info), resume: 0)
        }
    }

    private func playFirstEpisodeFromServer(startOver: Bool) {
        guard let sessionJSON = AppState.shared.sessionJSON, let seriesID = info?.id ?? (initialKind == "Series" ? itemID : nil) else { return }
        let seriesTitle = info?.title ?? initialItem?.title ?? ""
        Task { @MainActor [weak self] in
            do {
                var seasonID = self?.seasons.first?.id
                if seasonID == nil {
                    let fetched = try await SpliceAPI.seasons(sessionJSON: sessionJSON, seriesID: seriesID)
                    self?.seasons = fetched
                    self?.buildSeasonChips()
                    seasonID = fetched.first?.id
                }
                guard let seasonID else { return }
                let eps = try await SpliceAPI.episodes(sessionJSON: sessionJSON, seriesID: seriesID, seasonID: seasonID)
                guard let first = eps.first else { return }
                let line = [first.codeLabel, first.title].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
                self?.play(itemID: first.id, title: seriesTitle, subtitle: line, resume: startOver ? 0 : max(0, first.resume))
            } catch {
                self?.showEpisodesMessage("Couldn't start playback.", retry: false)
            }
        }
    }

    private func play(itemID: String, title: String, subtitle: String, resume: Double) {
        guard let sessionJSON = AppState.shared.sessionJSON else { return }
        let player = PlayerViewController(sessionJSON: sessionJSON, itemID: itemID, title: title, subtitle: subtitle, resume: resume)
        present(player, animated: true)
    }

    // MARK: Zoom transition support

    func posterFrame(in container: UIView) -> CGRect {
        posterImageView.layoutIfNeeded()
        return posterImageView.convert(posterImageView.bounds, to: container)
    }

    func setTransitionOverlayHidden(_ hidden: Bool) {}

    @objc private func handleEdgePan(_ gesture: UIScreenEdgePanGestureRecognizer) {
        guard let nav = navigationController else { return }
        let coordinator = ZoomTransitionCoordinator.shared
        switch gesture.state {
        case .began:
            coordinator.beginInteractivePop(in: nav)
        case .changed:
            let translation = max(0, gesture.translation(in: view).x)
            coordinator.update(progress: translation / max(1, view.bounds.width))
        case .ended, .cancelled:
            let translation = gesture.translation(in: view).x
            let velocity = gesture.velocity(in: view).x
            let progress = translation / max(1, view.bounds.width)
            if progress > 0.32 || (velocity > 700 && progress > 0.06) {
                coordinator.finish()
            } else {
                coordinator.cancel()
            }
        default:
            break
        }
    }
}

// MARK: - Supporting views

final class GradientOverlayView: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    init(colors: [CGColor], locations: [NSNumber]) {
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        let gradient = layer as! CAGradientLayer
        gradient.colors = colors
        gradient.locations = locations
        gradient.startPoint = CGPoint(x: 0.5, y: 0)
        gradient.endPoint = CGPoint(x: 0.5, y: 1)
    }

    required init?(coder: NSCoder) { fatalError() }
}

final class SeasonChip: UIButton {
    private let labelText: String

    init(title: String) {
        labelText = title
        super.init(frame: .zero)
        setTitle(title, for: .normal)
        titleLabel?.font = Theme.font(14, .regular, textStyle: .subheadline)
        titleLabel?.adjustsFontForContentSizeCategory = true
        layer.cornerCurve = .continuous
        clipsToBounds = true
        updateColors()
    }

    required init?(coder: NSCoder) { fatalError() }

    override var intrinsicContentSize: CGSize {
        let base = super.intrinsicContentSize
        return CGSize(width: base.width + 28, height: max(34, base.height + 16))
    }

    override var isSelected: Bool {
        didSet { updateColors() }
    }

    override var isHighlighted: Bool {
        didSet { alpha = isHighlighted ? 0.7 : 1 }
    }

    private func updateColors() {
        if isSelected {
            backgroundColor = Theme.accent
            setTitleColor(.white, for: .normal)
            accessibilityTraits = [.button, .selected]
        } else {
            backgroundColor = Theme.surface
            setTitleColor(Theme.secondary, for: .normal)
            accessibilityTraits = .button
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        layer.cornerRadius = bounds.height / 2
    }
}

/// One episode row in a show's detail page: 16:9 still with progress, code/runtime, title, overview.
final class EpisodeRowView: UIControl {
    var onTap: (() -> Void)?
    private let stillView = FadeImageView()
    private let progressBar = ProgressBarView()

    init(episode: Episode, server: String) {
        super.init(frame: .zero)
        isAccessibilityElement = true
        accessibilityTraits = .button
        accessibilityIdentifier = "episode.\(episode.id)"

        stillView.layer.cornerRadius = 6
        stillView.translatesAutoresizingMaskIntoConstraints = false
        progressBar.translatesAutoresizingMaskIntoConstraints = false
        let stillWrap = UIView()
        stillWrap.translatesAutoresizingMaskIntoConstraints = false
        stillWrap.addSubview(stillView)
        stillWrap.addSubview(progressBar)

        let title = UILabel()
        title.text = episode.title
        Theme.styleLabel(title, font: Theme.font(14, .regular, textStyle: .subheadline), lines: 2)

        var subParts: [String] = []
        if let code = episode.codeLabel { subParts.append(code) }
        if let runtime = episode.runtime, !runtime.isEmpty { subParts.append(runtime) }
        if episode.played { subParts.append("Watched") }
        let sub = UILabel()
        sub.text = subParts.joined(separator: " · ")
        Theme.styleLabel(sub, font: Theme.font(12, .regular, textStyle: .caption1), color: Theme.secondary, lines: 1)

        let textStack = UIStackView(arrangedSubviews: [title, sub])
        textStack.axis = .vertical
        textStack.alignment = .fill
        textStack.spacing = 3
        if !episode.overview.isEmpty {
            let overview = UILabel()
            overview.text = episode.overview
            Theme.styleLabel(overview, font: Theme.font(12, .regular, textStyle: .caption1), color: Theme.secondary.withAlphaComponent(0.86), lines: 2)
            textStack.addArrangedSubview(overview)
            textStack.setCustomSpacing(4, after: sub)
        }
        textStack.translatesAutoresizingMaskIntoConstraints = false

        addSubview(stillWrap)
        addSubview(textStack)
        NSLayoutConstraint.activate([
            stillWrap.leadingAnchor.constraint(equalTo: leadingAnchor),
            stillWrap.topAnchor.constraint(equalTo: topAnchor),
            stillWrap.widthAnchor.constraint(equalToConstant: 128),
            stillWrap.heightAnchor.constraint(equalToConstant: 72),
            stillView.topAnchor.constraint(equalTo: stillWrap.topAnchor),
            stillView.leadingAnchor.constraint(equalTo: stillWrap.leadingAnchor),
            stillView.trailingAnchor.constraint(equalTo: stillWrap.trailingAnchor),
            stillView.bottomAnchor.constraint(equalTo: stillWrap.bottomAnchor),
            progressBar.leadingAnchor.constraint(equalTo: stillWrap.leadingAnchor, constant: 6),
            progressBar.trailingAnchor.constraint(equalTo: stillWrap.trailingAnchor, constant: -6),
            progressBar.bottomAnchor.constraint(equalTo: stillWrap.bottomAnchor, constant: -6),
            progressBar.heightAnchor.constraint(equalToConstant: 4),

            textStack.leadingAnchor.constraint(equalTo: stillWrap.trailingAnchor, constant: 12),
            textStack.trailingAnchor.constraint(equalTo: trailingAnchor),
            textStack.topAnchor.constraint(equalTo: topAnchor, constant: 0),
            textStack.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor),
            bottomAnchor.constraint(greaterThanOrEqualTo: stillWrap.bottomAnchor, constant: 0),
            heightAnchor.constraint(greaterThanOrEqualToConstant: 72),
        ])

        stillView.setImage(
            MediaImage.still(server: server, episode: episode),
            pointSize: CGSize(width: 128, height: 72),
            blurSize: CGSize(width: 32, height: 18)
        )
        progressBar.setProgress(episode.progress)

        var label = episode.title
        if !subParts.isEmpty { label += ", \(subParts.joined(separator: ", "))" }
        accessibilityLabel = label
        accessibilityHint = "Plays episode"

        addTarget(self, action: #selector(tapped), for: .touchUpInside)
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { alpha = isHighlighted ? 0.65 : 1 }
    }

    @objc private func tapped() { onTap?() }
}
