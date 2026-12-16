// Home: the core's rows (Continue Watching, Next Up, Recently Added) as horizontal shelves of
// poster cards with progress bars. Diffable data source + compositional layout + prefetching.

import UIKit
import SpliceCore

final class HomeViewController: UIViewController, UICollectionViewDataSourcePrefetching {
    enum Section: Hashable {
        case row(String)
    }

    private var collectionView: UICollectionView!
    private var dataSource: UICollectionViewDiffableDataSource<Section, Item>!
    private var rows: [HomeRow] = []
    private var sectionTitles: [String] = []
    private var cardWidth: CGFloat = 132
    private var loadTask: Task<Void, Never>?
    private var statusView: StatusView?

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Theme.bg
        title = "Home"
        navigationItem.largeTitleDisplayMode = .always
        configureCollectionView()
        configureDataSource()
        updateAccountMenu()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        updateAccountMenu()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        navigationController?.interactivePopGestureRecognizer?.isEnabled = true
        if rows.isEmpty {
            load()
        }
    }

    // MARK: Collection view

    private func configureCollectionView() {
        collectionView = UICollectionView(frame: .zero, collectionViewLayout: makeLayout())
        collectionView.backgroundColor = Theme.bg
        collectionView.alwaysBounceVertical = true
        collectionView.contentInset.bottom = 24
        collectionView.showsVerticalScrollIndicator = true
        collectionView.prefetchDataSource = self
        collectionView.delegate = self
        collectionView.accessibilityIdentifier = "home.collection"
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

        let refresh = UIRefreshControl()
        refresh.addTarget(self, action: #selector(pulledToRefresh), for: .valueChanged)
        collectionView.refreshControl = refresh
    }

    private func makeLayout() -> UICollectionViewCompositionalLayout {
        let config = UICollectionViewCompositionalLayoutConfiguration()
        config.interSectionSpacing = 26
        config.scrollDirection = .vertical
        return UICollectionViewCompositionalLayout(sectionProvider: { [weak self] index, environment in
            guard let self, index < self.sectionTitles.count else { return nil }
            let containerWidth = environment.container.effectiveContentSize.width
            let cardW = CardMetrics.shelfCardWidth(containerWidth: containerWidth)
            self.cardWidth = cardW
            let itemHeight = CardMetrics.height(width: cardW)

            let itemSize = NSCollectionLayoutSize(widthDimension: .absolute(cardW), heightDimension: .absolute(itemHeight))
            let item = NSCollectionLayoutItem(layoutSize: itemSize)
            item.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 6, bottom: 0, trailing: 6)
            let groupSize = NSCollectionLayoutSize(widthDimension: .absolute(cardW + 12), heightDimension: .absolute(itemHeight))
            let group = NSCollectionLayoutGroup.horizontal(layoutSize: groupSize, subitems: [item])

            let section = NSCollectionLayoutSection(group: group)
            section.orthogonalScrollingBehavior = .continuous
            section.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 10, bottom: 0, trailing: 10)
            section.supplementariesFollowContentInsets = false

            let headerSize = NSCollectionLayoutSize(widthDimension: .fractionalWidth(1), heightDimension: .estimated(ShelfHeaderView.height))
            let header = NSCollectionLayoutBoundarySupplementaryItem(
                layoutSize: headerSize,
                elementKind: UICollectionView.elementKindSectionHeader,
                alignment: .top
            )
            header.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 0, bottom: 8, trailing: 0)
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
                cardWidth: self.cardWidth,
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

    // MARK: Loading

    @objc private func pulledToRefresh() {
        load()
    }

    private func load() {
        guard let sessionJSON = AppState.shared.sessionJSON else { return }
        loadTask?.cancel()
        if rows.isEmpty {
            showStatus(StatusView(message: "Loading Home…", showSpinner: true))
        }
        loadTask = Task { @MainActor [weak self] in
            do {
                let fetched = try await SpliceAPI.home(sessionJSON: sessionJSON)
                guard let self, !Task.isCancelled else { return }
                let nonEmpty = fetched.filter { !$0.items.isEmpty }
                self.rows = nonEmpty
                self.sectionTitles = nonEmpty.map(\.title)
                self.applySnapshot()
                if nonEmpty.isEmpty {
                    self.showStatus(StatusView(message: "Nothing here yet.", retryTitle: "Retry") { [weak self] in self?.load() })
                } else {
                    self.hideStatus()
                }
                self.collectionView.refreshControl?.endRefreshing()
            } catch {
                guard let self, !Task.isCancelled else { return }
                self.collectionView.refreshControl?.endRefreshing()
                if self.rows.isEmpty {
                    let message = (error as? CoreError)?.userMessage ?? error.localizedDescription
                    self.showStatus(StatusView(message: message, retryTitle: "Retry") { [weak self] in self?.load() })
                }
            }
        }
    }

    private func applySnapshot() {
        var snapshot = NSDiffableDataSourceSnapshot<Section, Item>()
        for row in rows {
            let section = Section.row(row.title)
            snapshot.appendSections([section])
            var seen = Set<String>()
            let unique = row.items.filter { seen.insert($0.id).inserted }
            snapshot.appendItems(unique, toSection: section)
        }
        dataSource.apply(snapshot, animatingDifferences: false)
    }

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

    // MARK: Account menu

    private func updateAccountMenu() {
        let profiles = AppState.shared.profiles?.allProfiles ?? []
        let current = AppState.shared.currentProfile
        var children: [UIMenuElement] = []
        if !profiles.isEmpty {
            let actions = profiles.map { choice -> UIAction in
                let isCurrent = current?.profile.userId == choice.profile.userId && current?.server.url == choice.server.url
                return UIAction(
                    title: "\(choice.profile.name) — \(choice.server.name)",
                    image: UIImage(systemName: "person.circle"),
                    state: isCurrent ? .on : .off
                ) { [weak self] _ in
                    self?.switchProfile(choice)
                }
            }
            children.append(UIMenu(title: "Profiles", options: .displayInline, children: actions))
        }
        children.append(UIAction(title: "Add Account", image: UIImage(systemName: "plus.circle")) { [weak self] _ in
            self?.presentAddAccount()
        })
        if let profile = current {
            children.append(UIAction(
                title: "Sign Out \(profile.profile.name)",
                image: UIImage(systemName: "rectangle.portrait.and.arrow.right"),
                attributes: .destructive
            ) { [weak self] _ in
                self?.signOut()
            })
        }
        let button = UIBarButtonItem(
            image: UIImage(systemName: "person.crop.circle"),
            menu: UIMenu(title: "", children: children)
        )
        button.accessibilityLabel = "Account"
        navigationItem.rightBarButtonItem = button
    }

    private func switchProfile(_ choice: ProfileChoice) {
        Task { @MainActor in
            do {
                try await AppState.shared.activate(serverUrl: choice.server.url, userId: choice.profile.userId)
            } catch {
                self.presentError(error)
            }
        }
    }

    private func presentAddAccount() {
        let vc = SignInViewController()
        vc.showsCancel = true
        let nav = UINavigationController(rootViewController: vc)
        nav.setNavigationBarHidden(true, animated: false)
        nav.modalPresentationStyle = .fullScreen
        present(nav, animated: true)
    }

    private func signOut() {
        Task { @MainActor in
            await AppState.shared.signOutCurrent()
        }
    }

    private func presentError(_ error: Error) {
        let alert = UIAlertController(
            title: "Something went wrong",
            message: (error as? CoreError)?.userMessage ?? error.localizedDescription,
            preferredStyle: .alert
        )
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }

    // MARK: Prefetch

    func collectionView(_ collectionView: UICollectionView, prefetchItemsAt indexPaths: [IndexPath]) {
        let server = AppState.shared.server
        let point = CGSize(width: cardWidth, height: ceil(cardWidth * 1.5))
        for indexPath in indexPaths {
            guard let item = dataSource.itemIdentifier(for: indexPath),
                  let spec = MediaImage.poster(server: server, item: item) else { continue }
            ImagePipeline.shared.prefetch(url: spec.url, pointSize: point)
        }
    }
}

// MARK: - Selection + zoom source

extension HomeViewController: UICollectionViewDelegate, ZoomTransitionSource {
    func collectionView(_ collectionView: UICollectionView, didSelectItemAt indexPath: IndexPath) {
        collectionView.deselectItem(at: indexPath, animated: true)
        guard let item = dataSource.itemIdentifier(for: indexPath) else { return }
        let detail: DetailViewController
        if item.isEpisode, let seriesID = item.seriesId {
            detail = DetailViewController(itemID: seriesID, kind: "Series", initialItem: item, sourceViewController: self)
        } else {
            detail = DetailViewController(itemID: item.id, kind: item.kind, initialItem: item, sourceViewController: self)
        }
        navigationController?.pushViewController(detail, animated: true)
    }

    func zoomSourceFrame(itemID: String, in container: UIView) -> (frame: CGRect, cornerRadius: CGFloat)? {
        for indexPath in collectionView.indexPathsForVisibleItems {
            guard let item = dataSource.itemIdentifier(for: indexPath), item.id == itemID,
                  let cell = collectionView.cellForItem(at: indexPath) as? MediaCardCell else { continue }
            let frame = cell.imageView.convert(cell.imageView.bounds, to: container)
            return (frame, 8)
        }
        return nil
    }
}
