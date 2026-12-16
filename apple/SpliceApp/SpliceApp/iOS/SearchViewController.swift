// Search: debounced queries through the core (`searchMedia` → movies, shows, episodes)
// grouped into poster grids with shared-element navigation to the detail page.

import UIKit
import SpliceCore

final class SearchViewController: UIViewController, UISearchResultsUpdating, UICollectionViewDataSourcePrefetching, UICollectionViewDelegate {
    enum Section: Hashable {
        case group(String)
    }

    private var collectionView: UICollectionView!
    private var dataSource: UICollectionViewDiffableDataSource<Section, Item>!
    private let searchController = UISearchController(searchResultsController: nil)

    private var groups: [(title: String, items: [Item])] = []
    private var sectionTitles: [String] = []
    private var itemWidth: CGFloat = 115
    private var statusView: StatusView?

    private var debounceTask: Task<Void, Never>?
    private var queryGeneration = 0
    private var currentTerm = ""

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Theme.bg
        title = "Search"
        navigationItem.largeTitleDisplayMode = .always
        definesPresentationContext = true
        configureSearch()
        configureCollectionView()
        configureDataSource()
        showStatus(StatusView(message: "Search for movies, shows and episodes."))
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        navigationController?.interactivePopGestureRecognizer?.isEnabled = true
    }

    private func configureSearch() {
        searchController.searchResultsUpdater = self
        searchController.obscuresBackgroundDuringPresentation = false
        searchController.searchBar.placeholder = "Movies, shows, episodes"
        searchController.searchBar.searchBarStyle = .minimal
        searchController.searchBar.autocapitalizationType = .none
        searchController.searchBar.autocorrectionType = .no
        searchController.searchBar.keyboardAppearance = .dark
        searchController.searchBar.searchTextField.textColor = Theme.text
        searchController.searchBar.searchTextField.font = Theme.font(16, .regular, textStyle: .body)
        searchController.searchBar.searchTextField.accessibilityIdentifier = "search.field"
        navigationItem.searchController = searchController
        navigationItem.hidesSearchBarWhenScrolling = false
    }

    private func configureCollectionView() {
        collectionView = UICollectionView(frame: .zero, collectionViewLayout: makeLayout())
        collectionView.backgroundColor = Theme.bg
        collectionView.alwaysBounceVertical = true
        collectionView.keyboardDismissMode = .onDrag
        collectionView.contentInset.bottom = 24
        collectionView.prefetchDataSource = self
        collectionView.delegate = self
        collectionView.accessibilityIdentifier = "search.collection"
        collectionView.register(MediaCardCell.self, forCellWithReuseIdentifier: MediaCardCell.reuseIdentifier)
        collectionView.register(
            ShelfHeaderView.self,
            forSupplementaryViewOfKind: UICollectionView.elementKindSectionHeader,
            withReuseIdentifier: ShelfHeaderView.reuseIdentifier
        )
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
        config.interSectionSpacing = 22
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
            section.contentInsets = NSDirectionalEdgeInsets(top: 6, leading: 16, bottom: 6, trailing: 16)
            section.supplementariesFollowContentInsets = false

            let headerSize = NSCollectionLayoutSize(widthDimension: .fractionalWidth(1), heightDimension: .estimated(ShelfHeaderView.height))
            let header = NSCollectionLayoutBoundarySupplementaryItem(
                layoutSize: headerSize,
                elementKind: UICollectionView.elementKindSectionHeader,
                alignment: .top
            )
            header.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 0, bottom: 4, trailing: 0)
            section.boundarySupplementaryItems = [header]
            return section
        }, configuration: config)
    }

    private func configureDataSource() {
        dataSource = UICollectionViewDiffableDataSource<Section, Item>(collectionView: collectionView) { [weak self] cv, indexPath, item in
            let cell = cv.dequeueReusableCell(withReuseIdentifier: MediaCardCell.reuseIdentifier, for: indexPath) as! MediaCardCell
            guard let self else { return cell }
            cell.configure(
                item: item,
                server: AppState.shared.server,
                cardWidth: self.itemWidth,
                actionHint: item.isEpisode ? "Shows the series" : "Shows details"
            )
            return cell
        }
        dataSource.supplementaryViewProvider = { [weak self] cv, kind, indexPath in
            let header = cv.dequeueReusableSupplementaryView(
                ofKind: kind, withReuseIdentifier: ShelfHeaderView.reuseIdentifier, for: indexPath
            ) as! ShelfHeaderView
            if let self, indexPath.section < self.sectionTitles.count {
                header.configure(title: self.sectionTitles[indexPath.section])
            }
            return header
        }
    }

    // MARK: Search

    func updateSearchResults(for searchController: UISearchController) {
        let term = (searchController.searchBar.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        debounceTask?.cancel()
        queryGeneration += 1
        let generation = queryGeneration
        currentTerm = term
        if term.isEmpty {
            groups = []
            sectionTitles = []
            applySnapshot()
            showStatus(StatusView(message: "Search for movies, shows and episodes."))
            return
        }
        debounceTask = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 300_000_000)
            guard !Task.isCancelled, let self, generation == self.queryGeneration else { return }
            await self.performSearch(term: term, generation: generation)
        }
    }

    private func performSearch(term: String, generation: Int) async {
        guard let sessionJSON = AppState.shared.sessionJSON else { return }
        if groups.isEmpty {
            showStatus(StatusView(message: "Searching…", showSpinner: true))
        }
        do {
            let items = try await SpliceAPI.search(sessionJSON: sessionJSON, term: term)
            guard generation == queryGeneration, term == currentTerm else { return }
            let movies = items.filter { $0.isMovie }
            let shows = items.filter { $0.kind == "Series" }
            let episodes = items.filter { $0.isEpisode }
            var built: [(String, [Item])] = []
            if !movies.isEmpty { built.append(("Movies", movies)) }
            if !shows.isEmpty { built.append(("Shows", shows)) }
            if !episodes.isEmpty { built.append(("Episodes", episodes)) }
            groups = built
            sectionTitles = built.map(\.0)
            applySnapshot()
            if built.isEmpty {
                showStatus(StatusView(message: "No results for “\(term)”."))
            } else {
                hideStatus()
            }
        } catch {
            guard generation == queryGeneration, term == currentTerm else { return }
            let message = (error as? CoreError)?.userMessage ?? error.localizedDescription
            showStatus(StatusView(message: message, retryTitle: "Retry") { [weak self] in
                guard let self else { return }
                Task { @MainActor in
                    await self.performSearch(term: term, generation: generation)
                }
            })
        }
    }

    private func applySnapshot() {
        var snapshot = NSDiffableDataSourceSnapshot<Section, Item>()
        for group in groups {
            let section = Section.group(group.title)
            snapshot.appendSections([section])
            var seen = Set<String>()
            snapshot.appendItems(group.items.filter { seen.insert($0.id).inserted }, toSection: section)
        }
        dataSource.apply(snapshot, animatingDifferences: false)
    }

    private func showStatus(_ view: StatusView) {
        statusView?.removeFromSuperview()
        statusView = view
        self.view.addSubview(view)
        NSLayoutConstraint.activate([
            view.centerYAnchor.constraint(equalTo: self.view.centerYAnchor, constant: 24),
            view.leadingAnchor.constraint(equalTo: self.view.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: self.view.trailingAnchor),
        ])
    }

    private func hideStatus() {
        statusView?.removeFromSuperview()
        statusView = nil
    }

    // MARK: Prefetch + selection

    func collectionView(_ collectionView: UICollectionView, prefetchItemsAt indexPaths: [IndexPath]) {
        let server = AppState.shared.server
        let point = CGSize(width: itemWidth, height: ceil(itemWidth * 1.5))
        for indexPath in indexPaths {
            guard let item = dataSource.itemIdentifier(for: indexPath),
                  let spec = MediaImage.poster(server: server, item: item) else { continue }
            ImagePipeline.shared.prefetch(url: spec.url, pointSize: point)
        }
    }

    func collectionView(_ collectionView: UICollectionView, didSelectItemAt indexPath: IndexPath) {
        collectionView.deselectItem(at: indexPath, animated: true)
        searchController.searchBar.resignFirstResponder()
        guard let item = dataSource.itemIdentifier(for: indexPath) else { return }
        let detail: DetailViewController
        if item.isEpisode, let seriesID = item.seriesId {
            detail = DetailViewController(
                itemID: seriesID,
                kind: "Series",
                initialItem: item,
                sourceViewController: self,
                preferredSeasonID: item.seasonId
            )
        } else {
            detail = DetailViewController(itemID: item.id, kind: item.kind, initialItem: item, sourceViewController: self)
        }
        navigationController?.pushViewController(detail, animated: true)
    }
}

extension SearchViewController: ZoomTransitionSource {
    func zoomSourceFrame(itemID: String, in container: UIView) -> (frame: CGRect, cornerRadius: CGFloat)? {
        for indexPath in collectionView.indexPathsForVisibleItems {
            guard let item = dataSource.itemIdentifier(for: indexPath), item.id == itemID,
                  let cell = collectionView.cellForItem(at: indexPath) as? MediaCardCell else { continue }
            return (cell.imageView.convert(cell.imageView.bounds, to: container), 8)
        }
        return nil
    }
}
