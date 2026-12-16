import UIKit

/// Root tab bar: Home, Movies, Shows, Search. Each tab is a real UINavigationController with a
/// large-title root screen; the system bar appearance (glass on iOS 26) is left untouched.
/// On iOS 18+ the tabs use the UITab API and the system UISearchTab for Search.
final class MainTabBarController: UITabBarController, UITabBarControllerDelegate {
    override func viewDidLoad() {
        super.viewDidLoad()
        delegate = self
        if #available(iOS 18.0, *) {
            configureTabsModern()
        } else {
            configureTabsLegacy()
        }
    }

    // MARK: iOS 18+ UITab API (UISearchTab integrates search with the tab bar)

    @available(iOS 18.0, *)
    private func configureTabsModern() {
        let homeTab = UITab(title: "Home", image: UIImage(systemName: "house"), identifier: "tab.home") { [weak self] _ in
            self?.wrap(HomeViewController(), largeTitle: true) ?? UINavigationController()
        }
        let moviesTab = UITab(title: "Movies", image: UIImage(systemName: "film"), identifier: "tab.movies") { [weak self] _ in
            self?.wrap(LibraryGridViewController(mode: .movies), largeTitle: true) ?? UINavigationController()
        }
        let showsTab = UITab(title: "Shows", image: UIImage(systemName: "tv"), identifier: "tab.shows") { [weak self] _ in
            self?.wrap(LibraryGridViewController(mode: .shows), largeTitle: true) ?? UINavigationController()
        }
        let searchTab = UISearchTab { [weak self] _ in
            self?.wrap(SearchViewController(), largeTitle: true) ?? UINavigationController()
        }
        if #available(iOS 26.0, *) {
            searchTab.automaticallyActivatesSearch = true
        }
        tabs = [homeTab, moviesTab, showsTab, searchTab]
    }

    private func configureTabsLegacy() {
        let home = wrap(HomeViewController(), largeTitle: true)
        home.tabBarItem = UITabBarItem(title: "Home", image: UIImage(systemName: "house"), selectedImage: UIImage(systemName: "house.fill"))
        let movies = wrap(LibraryGridViewController(mode: .movies), largeTitle: true)
        movies.tabBarItem = UITabBarItem(title: "Movies", image: UIImage(systemName: "film"), selectedImage: UIImage(systemName: "film.fill"))
        let shows = wrap(LibraryGridViewController(mode: .shows), largeTitle: true)
        shows.tabBarItem = UITabBarItem(title: "Shows", image: UIImage(systemName: "tv"), selectedImage: UIImage(systemName: "tv.fill"))
        let search = wrap(SearchViewController(), largeTitle: true)
        search.tabBarItem = UITabBarItem(tabBarSystemItem: .search, tag: 3)
        viewControllers = [home, movies, shows, search]
    }

    private func wrap(_ root: UIViewController, largeTitle: Bool) -> UINavigationController {
        let nav = UINavigationController(rootViewController: root)
        nav.navigationBar.prefersLargeTitles = largeTitle
        return nav
    }

    // Re-selecting the current tab scrolls its list back to the top (or pops to root).
    func tabBarController(_ tabBarController: UITabBarController, didSelect viewController: UIViewController) {
        guard let nav = tabBarController.selectedViewController as? UINavigationController else { return }
        if nav.viewControllers.count > 1 {
            nav.popToRootViewController(animated: true)
            return
        }
        if let scrollView = nav.viewControllers.first?.view.subviews.compactMap({ $0 as? UIScrollView }).first {
            let top = CGPoint(x: 0, y: -scrollView.adjustedContentInset.top)
            scrollView.setContentOffset(top, animated: true)
        }
    }
}
