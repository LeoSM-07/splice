// Movies / Shows: a paged poster grid backed by the core's `libraryQuery` (sort key + direction),
// with a diffable data source, compositional layout, prefetching, and off-main image decoding.

import UIKit
import SpliceCore

final class LibraryGridViewController: UIViewController, UICollectionViewDataSourcePrefetching, UICollectionViewDelegate {
    struct Mode {
        let title: String
        let libraryKind: String
        let placeholder: String

        static let movies = Mode(title: "Movies", libraryKind: "movies", placeholder: "No movies library on this server.")
        static let shows = Mode(title: "Shows", libraryKind: "tvshows", placeholder: "No shows library on this server.")
    }

    private static let sortOptions: [(key: String, label: String)] = [
        ("title", "Title"),
        ("date-added", "Date added"),
        ("release-date", "Release date"),
        ("rating", "Rating"),
        ("runtime", "Runtime"),
        ("random", "Random"),
    ]

    private let mode: Mode
    private var collectionView: UICollectionView!
    private var dataSource: UICollectionViewDiffableDataSource<Int, Item>!

    private var library: Library?
    private var libraryJSON: String?
    private var items: [Item] = []
    private var total = 0
    private var nextStart = 0
    private var hasLoadedPage = false
    private var loadingPage = false
    private var loadFailed = false
    private var generation = 0
    private let pageSize = 100

    private var sortKey = "title"
    private var sortDir = "asc"
    private var itemWidth: CGFloat = 115
    private var statusView: StatusView?
    private var initialTask: Task<Void, Never>?

    init(mode: Mode) {
        self.mode = mode
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Theme.bg
        title = mode.title
        navigationItem.largeTitleDisplayMode = .always
        configureCollectionView()
        configureDataSource()
        updateSortMenu()
        loadLibrary()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        navigationController?.interactivePopGestureRecognizer?.isEnabled = true
        if library != nil, items.isEmpty, !loadingPage, !hasLoadedPage, statusView != nil, initialTask == nil {
            resetAndLoad()
        }
    }

    // MARK: Setup

    private func configureCollectionView() {
        collectionView = UICollectionView(frame: .zero, collectionViewLayout: makeLayout())
        collectionView.backgroundColor = Theme.bg
        collectionView.alwaysBounceVertical = true
        collectionView.contentInset.bottom = 24
        collectionView.prefetchDataSource = self
        collectionView.delegate = self
        collectionView.accessibilityIdentifier = "library.collection"
        collectionView.register(MediaCardCell.self, forCellWithReuseIdentifier: MediaCardCell.reuseIdentifier)
        collectionView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(collectionView)
        NSLayoutConstraint.activate([
            collectionView.topAnchor.constraint(equalTo: view.topAnchor),
            collectionView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            collectionView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            collectionView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
    }

    private func makeLayout() -> UICollectionViewCompositionalLayout {
        let config = UICollectionViewCompositionalLayoutConfiguration()
        config.scrollDirection = .vertical
        return UICollectionViewCompositionalLayout(sectionProvider: { [weak self] _, environment in
            let containerWidth = environment.container.effectiveContentSize.width
            let cols = CardMetrics.gridColumns(containerWidth: containerWidth)
            let itemW = CardMetrics.gridItemWidth(containerWidth: containerWidth)
            self?.itemWidth = itemW
            let itemH = CardMetrics.height(width: itemW)

            let itemSize = NSCollectionLayoutSize(widthDimension: .absolute(itemW), heightDimension: .absolute(itemH))
            let item = NSCollectionLayoutItem(layoutSize: itemSize)
            let groupSize = NSCollectionLayoutSize(widthDimension: .fractionalWidth(1), heightDimension: .absolute(itemH))
            let group = NSCollectionLayoutGroup.horizontal(layoutSize: groupSize, repeatingSubitem: item, count: cols)
            group.interItemSpacing = .fixed(12)

            let section = NSCollectionLayoutSection(group: group)
            section.interGroupSpacing = 18
            section.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 16, bottom: 24, trailing: 16)
            return section
        }, configuration: config)
    }

    private func configureDataSource() {
        dataSource = UICollectionViewDiffableDataSource<Int, Item>(collectionView: collectionView) { [weak self] cv, indexPath, item in
            let cell = cv.dequeueReusableCell(withReuseIdentifier: MediaCardCell.reuseIdentifier, for: indexPath) as! MediaCardCell
            guard let self else { return cell }
            cell.configure(item: item, server: AppState.shared.server, cardWidth: self.itemWidth)
            return cell
        }
    }

    // MARK: Library + pages

    private func loadLibrary() {
        let kind = mode.libraryKind
        if library != nil {
            resetAndLoad()
            return
        }
        initialTask?.cancel()
        showStatus(StatusView(message: "Loading \(mode.title)…", showSpinner: true))
        initialTask = Task { @MainActor [weak self] in
            do {
                let lib = try await AppState.shared.library(kind: kind)
                guard let self, !Task.isCancelled else { return }
                self.initialTask = nil
                guard let lib else {
                    self.showStatus(StatusView(message: self.mode.placeholder))
                    return
                }
                self.library = lib
                let data = try JSONEncoder().encode(lib)
                self.libraryJSON = String(data: data, encoding: .utf8)
                self.resetAndLoad()
            } catch {
                guard let self, !Task.isCancelled else { return }
                self.initialTask = nil
                let message = (error as? CoreError)?.userMessage ?? error.localizedDescription
                self.showStatus(StatusView(message: message, retryTitle: "Retry") { [weak self] in self?.loadLibrary() })
            }
        }
    }

    private func resetAndLoad() {
        generation += 1
        items = []
        total = 0
        nextStart = 0
        hasLoadedPage = false
        loadingPage = false
        loadFailed = false
        applySnapshot()
        collectionView.setContentOffset(CGPoint(x: 0, y: -collectionView.adjustedContentInset.top), animated: false)
        showStatus(StatusView(message: "Loading \(mode.title)…", showSpinner: true))
        loadNextPage()
    }

    private func loadNextPage() {
        guard !loadingPage, !loadFailed, let libraryJSON, let sessionJSON = AppState.shared.sessionJSON else { return }
        guard !hasLoadedPage || nextStart < total else { return }
        loadingPage = true
        let gen = generation
        let start = nextStart
        let key = sortKey
        let dir = sortDir
        Task { @MainActor [weak self] in
            do {
                let page = try await SpliceAPI.libraryPage(
                    sessionJSON: sessionJSON,
                    libraryJSON: libraryJSON,
                    sortKey: key,
                    sortDir: dir,
                    start: start,
                    limit: 100
                )
                guard let self, gen == self.generation else { return }
                self.loadingPage = false
                self.hasLoadedPage = true
                let existing = Set(self.items.map(\.id))
                let fresh = page.items.filter { !existing.contains($0.id) }
                self.items.append(contentsOf: fresh)
                self.nextStart = start + page.items.count
                self.total = page.total
                if page.items.isEmpty { self.nextStart = page.total }
                self.applySnapshot()
                if self.items.isEmpty {
                    self.showStatus(StatusView(message: "Nothing in this library yet."))
                } else {
                    self.hideStatus()
                }
            } catch {
                guard let self, gen == self.generation else { return }
                self.loadingPage = false
                if self.items.isEmpty {
                    let message = (error as? CoreError)?.userMessage ?? error.localizedDescription
                    self.showStatus(StatusView(message: message, retryTitle: "Retry") { [weak self] in
                        self?.loadFailed = false
                        self?.loadNextPage()
                    })
                } else {
                    self.loadFailed = true
                }
            }
        }
    }

    private func applySnapshot() {
        var snapshot = NSDiffableDataSourceSnapshot<Int, Item>()
        snapshot.appendSections([0])
        snapshot.appendItems(items, toSection: 0)
        dataSource.apply(snapshot, animatingDifferences: false)
    }

    // MARK: Sort menu

    private func updateSortMenu() {
        let selectedKey = sortKey
        let selectedDir = sortDir
        let keyActions = Self.sortOptions.map { option -> UIAction in
            UIAction(title: option.label, state: option.key == selectedKey ? .on : .off) { [weak self] _ in
                guard let self else { return }
                self.sortKey = option.key
                if option.key == "random" { self.sortDir = "asc" }
                self.updateSortMenu()
                self.resetAndLoad()
            }
        }
        var children: [UIMenuElement] = [UIMenu(title: "Sort by", options: .displayInline, children: keyActions)]
        if selectedKey != "random" {
            let dirActions: [UIAction] = [
                UIAction(title: "Ascending", state: selectedDir == "asc" ? .on : .off) { [weak self] _ in
                    guard let self, self.sortDir != "asc" else { return }
                    self.sortDir = "asc"
                    self.updateSortMenu()
                    self.resetAndLoad()
                },
                UIAction(title: "Descending", state: selectedDir == "desc" ? .on : .off) { [weak self] _ in
                    guard let self, self.sortDir != "desc" else { return }
                    self.sortDir = "desc"
                    self.updateSortMenu()
                    self.resetAndLoad()
                },
            ]
            children.append(UIMenu(title: "Order", options: .displayInline, children: dirActions))
        }
        let button = UIBarButtonItem(image: UIImage(systemName: "arrow.up.arrow.down"), menu: UIMenu(title: "", children: children))
        button.accessibilityLabel = "Sort"
        navigationItem.rightBarButtonItem = button
    }

    // MARK: Status

    private func showStatus(_ view: StatusView) {
        statusView?.removeFromSuperview()
        statusView = view
        self.view.addSubview(view)
        NSLayoutConstraint.activate([
            view.centerYAnchor.constraint(equalTo: self.view.centerYAnchor),
            view.leadingAnchor.constraint(equalTo: self.view.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: self.view.trailingAnchor),
        ])
    }

    private func hideStatus() {
        statusView?.removeFromSuperview()
        statusView = nil
    }

    // MARK: Prefetch + paging trigger

    func collectionView(_ collectionView: UICollectionView, prefetchItemsAt indexPaths: [IndexPath]) {
        let server = AppState.shared.server
        let point = CGSize(width: itemWidth, height: ceil(itemWidth * 1.5))
        for indexPath in indexPaths {
            guard indexPath.item < items.count else { continue }
            let item = items[indexPath.item]
            if let spec = MediaImage.poster(server: server, item: item) {
                ImagePipeline.shared.prefetch(url: spec.url, pointSize: point)
            }
        }
        if let maxIndex = indexPaths.map(\.item).max(), maxIndex >= items.count - 24 {
            loadNextPage()
        }
    }

    func collectionView(_ collectionView: UICollectionView, willDisplay cell: UICollectionViewCell, forItemAt indexPath: IndexPath) {
        if indexPath.item >= items.count - 16 {
            loadNextPage()
        }
    }

    func collectionView(_ collectionView: UICollectionView, didSelectItemAt indexPath: IndexPath) {
        collectionView.deselectItem(at: indexPath, animated: true)
        guard let item = dataSource.itemIdentifier(for: indexPath) else { return }
        let detail = DetailViewController(itemID: item.id, kind: item.kind, initialItem: item, sourceViewController: self)
        navigationController?.pushViewController(detail, animated: true)
    }
}

extension LibraryGridViewController: ZoomTransitionSource {
    func zoomSourceFrame(itemID: String, in container: UIView) -> (frame: CGRect, cornerRadius: CGFloat)? {
        for indexPath in collectionView.indexPathsForVisibleItems {
            guard let item = dataSource.itemIdentifier(for: indexPath), item.id == itemID,
                  let cell = collectionView.cellForItem(at: indexPath) as? MediaCardCell else { continue }
            return (cell.imageView.convert(cell.imageView.bounds, to: container), 8)
        }
        return nil
    }
}
