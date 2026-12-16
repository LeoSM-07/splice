import UIKit

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene,
        willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: windowScene)
        window.backgroundColor = Theme.bg
        window.overrideUserInterfaceStyle = .dark
        window.tintColor = Theme.accent
        self.window = window
        window.rootViewController = SplashViewController()
        window.makeKeyAndVisible()

        Task { @MainActor in
            await AppState.shared.bootstrap()
            self.installRoot(animated: false)
            NotificationCenter.default.addObserver(
                self,
                selector: #selector(self.sessionChanged),
                name: .spliceSessionChanged,
                object: nil
            )
        }
    }

    @objc private func sessionChanged() {
        Task { @MainActor in
            self.installRoot(animated: true)
        }
    }

    @MainActor
    private func installRoot(animated: Bool) {
        guard let window else { return }
        let root: UIViewController
        if AppState.shared.isSignedIn {
            root = MainTabBarController()
        } else {
            root = SignInViewController()
        }
        if animated, window.rootViewController != nil {
            UIView.transition(with: window, duration: 0.28, options: [.transitionCrossDissolve, .allowAnimatedContent]) {
                window.rootViewController = root
            }
        } else {
            window.rootViewController = root
        }
    }
}

/// Dark launch screen shown while the core boots and the active session loads.
final class SplashViewController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Theme.bg
        let wordmark = UILabel()
        wordmark.text = "Splice"
        Theme.styleLabel(wordmark, font: Theme.font(30, .semibold, textStyle: .title1))
        wordmark.textAlignment = .center
        wordmark.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(wordmark)
        let spinner = UIActivityIndicatorView(style: .medium)
        spinner.startAnimating()
        spinner.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(spinner)
        NSLayoutConstraint.activate([
            wordmark.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            wordmark.centerYAnchor.constraint(equalTo: view.centerYAnchor, constant: -20),
            spinner.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            spinner.topAnchor.constraint(equalTo: wordmark.bottomAnchor, constant: 20),
        ])
    }
}
