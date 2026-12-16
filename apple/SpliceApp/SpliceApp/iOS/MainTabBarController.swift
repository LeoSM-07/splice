import UIKit

/// Root tab bar: Home, Movies, Shows, Search. Each tab is its own navigation stack whose
/// delegate is the shared zoom-transition coordinator.
final class MainTabBarController: UITabBarController, UITabBarControllerDelegate {
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Theme.bg
        delegate = self
        configureTabs()
    }

    override var supportedInterfaceOrientations: UIInterfaceOrientationMask { .portrait }

    private func configureTabs() {
        let home = wrap(HomeViewController(), title: "Home", image: "house", selectedImage: "house.fill", identifier: "tab.home")
        let movies = wrap(LibraryGridViewController(mode: .movies), title: "Movies", image: "film", selectedImage: "film.fill", identifier: "tab.movies")
        let shows = wrap(LibraryGridViewController(mode: .shows), title: "Shows", image: "tv", selectedImage: "tv.fill", identifier: "tab.shows")
        let search = wrap(SearchViewController(), title: "Search", image: "magnifyingglass", selectedImage: "magnifyingglass", identifier: "tab.search")
        viewControllers = [home, movies, shows, search]
    }

    private func wrap(_ root: UIViewController, title: String, image: String, selectedImage: String, identifier: String) -> UINavigationController {
        let nav = UINavigationController(rootViewController: root)
        nav.navigationBar.prefersLargeTitles = true
        nav.delegate = ZoomTransitionCoordinator.shared
        nav.tabBarItem = UITabBarItem(
            title: title,
            image: UIImage(systemName: image),
            selectedImage: UIImage(systemName: selectedImage)
        )
        nav.tabBarItem.accessibilityIdentifier = identifier
        return nav
    }

    // Re-selecting the current tab scrolls its list back to the top (or pops to root).
    func tabBarController(_ tabBarController: UITabBarController, didSelect viewController: UIViewController) {
        guard let nav = viewController as? UINavigationController else { return }
        if nav.viewControllers.count > 1 {
            nav.popToRootViewController(animated: true)
            return
        }
        if let root = nav.viewControllers.first, let scrollView = root.view.subviews.compactMap({ $0 as? UIScrollView }).first {
            let top = CGPoint(x: 0, y: -scrollView.adjustedContentInset.top)
            scrollView.setContentOffset(top, animated: true)
        }
    }
}
