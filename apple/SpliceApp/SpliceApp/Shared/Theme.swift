// Design tokens shared by the native Splice app (matches the desktop palette: dark, restrained).
// Typography rule: Regular for body/labels, Medium for button labels only, Semibold for
// section headings/wordmark, Bold for page titles/detail hero.

import UIKit

extension UIColor {
    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(
            red: CGFloat((hex >> 16) & 0xFF) / 255.0,
            green: CGFloat((hex >> 8) & 0xFF) / 255.0,
            blue: CGFloat(hex & 0xFF) / 255.0,
            alpha: alpha
        )
    }
}

enum Motion {
    /// Reduce Motion (system setting, or the UI-test override to exercise the fallback).
    static var reduceMotion: Bool {
        UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.environment["SPLICE_E2E_REDUCE_MOTION"] == "1"
    }
}

enum Theme {
    static let bg = UIColor(hex: 0x080808)
    static let surface = UIColor(hex: 0x161616)
    static let card = UIColor(hex: 0x1E1E1E)
    static let raised = UIColor(hex: 0x242424)
    static let divider = UIColor(hex: 0x2E2E2E)
    static let accent = UIColor(hex: 0x4392F7)
    static let text = UIColor(hex: 0xF4F4F4)
    static let secondary = UIColor(hex: 0xA6A6A6)
    static let tertiary = UIColor(hex: 0x707070)
    static let danger = UIColor(hex: 0xFF6B6B)
    static let skeleton = UIColor(hex: 0x1A1A1A)
    static let track = UIColor(white: 1, alpha: 0.22)

    // MARK: Fonts (Dynamic Type aware via UIFontMetrics)

    enum Weight {
        static let regular: UIFont.Weight = .regular
        static let medium: UIFont.Weight = .medium
        static let semibold: UIFont.Weight = .semibold
        static let bold: UIFont.Weight = .bold
    }

    static func font(
        _ size: CGFloat,
        _ weight: UIFont.Weight = .regular,
        textStyle: UIFont.TextStyle = .body,
        maxPointSize: CGFloat? = nil
    ) -> UIFont {
        let base = UIFont.systemFont(ofSize: size, weight: weight)
        let metrics = UIFontMetrics(forTextStyle: textStyle)
        if let maxPointSize {
            return metrics.scaledFont(for: base, maximumPointSize: maxPointSize)
        }
        return metrics.scaledFont(for: base)
    }

    static func scaledValue(_ value: CGFloat, textStyle: UIFont.TextStyle) -> CGFloat {
        UIFontMetrics(forTextStyle: textStyle).scaledValue(for: value)
    }

    // MARK: Common styling

    static func styleLabel(_ label: UILabel, font: UIFont, color: UIColor = Theme.text, lines: Int = 1) {
        label.font = font
        label.textColor = color
        label.numberOfLines = lines
        label.adjustsFontForContentSizeCategory = true
        label.lineBreakMode = lines == 1 ? .byTruncatingTail : .byWordWrapping
    }

    static func standardNavAppearance() -> UINavigationBarAppearance {
        let nav = UINavigationBarAppearance()
        nav.configureWithOpaqueBackground()
        nav.backgroundColor = Theme.bg
        nav.shadowColor = .clear
        nav.titleTextAttributes = [
            .foregroundColor: Theme.text,
            .font: UIFont.systemFont(ofSize: 17, weight: .semibold),
        ]
        return nav
    }

    static func largeNavAppearance() -> UINavigationBarAppearance {
        let large = UINavigationBarAppearance()
        large.configureWithOpaqueBackground()
        large.backgroundColor = Theme.bg
        large.shadowColor = .clear
        large.titleTextAttributes = [
            .foregroundColor: Theme.text,
            .font: UIFont.systemFont(ofSize: 17, weight: .semibold),
        ]
        large.largeTitleTextAttributes = [
            .foregroundColor: Theme.text,
            .font: UIFont.systemFont(ofSize: 32, weight: .bold),
        ]
        return large
    }

    /// Restores the opaque dark bar used by the tab roots (after the detail page's clear bar).
    static func applyDefaultNavigation(to navigationController: UINavigationController?) {
        guard let bar = navigationController?.navigationBar else { return }
        bar.standardAppearance = standardNavAppearance()
        bar.compactAppearance = standardNavAppearance()
        bar.scrollEdgeAppearance = largeNavAppearance()
        bar.tintColor = Theme.text
    }

    /// Clear bar over the detail page's backdrop.
    static func applyTransparentNavigation(to navigationController: UINavigationController?) {
        guard let bar = navigationController?.navigationBar else { return }
        let clear = UINavigationBarAppearance()
        clear.configureWithTransparentBackground()
        clear.titleTextAttributes = [.foregroundColor: UIColor.clear]
        clear.shadowColor = .clear
        bar.standardAppearance = clear
        bar.compactAppearance = clear
        bar.scrollEdgeAppearance = clear
        bar.tintColor = .white
    }

    static func configureAppearance() {
        let nav = standardNavAppearance()
        let large = largeNavAppearance()
        UINavigationBar.appearance().standardAppearance = nav
        UINavigationBar.appearance().compactAppearance = nav
        UINavigationBar.appearance().scrollEdgeAppearance = large
        UINavigationBar.appearance().prefersLargeTitles = true
        UINavigationBar.appearance().tintColor = Theme.text

        let tab = UITabBarAppearance()
        tab.configureWithOpaqueBackground()
        tab.backgroundColor = Theme.bg
        tab.shadowColor = Theme.divider
        let item = tab.stackedLayoutAppearance
        item.normal.iconColor = Theme.secondary
        item.normal.titleTextAttributes = [
            .foregroundColor: Theme.secondary,
            .font: UIFont.systemFont(ofSize: 10, weight: .regular),
        ]
        item.selected.iconColor = Theme.accent
        item.selected.titleTextAttributes = [
            .foregroundColor: Theme.accent,
            .font: UIFont.systemFont(ofSize: 10, weight: .regular),
        ]
        UITabBar.appearance().standardAppearance = tab
        UITabBar.appearance().scrollEdgeAppearance = tab
        UITabBar.appearance().tintColor = Theme.accent
        UITabBar.appearance().unselectedItemTintColor = Theme.secondary

        UIRefreshControl.appearance().tintColor = Theme.secondary
        UIActivityIndicatorView.appearance().color = Theme.secondary
    }
}

// MARK: - Fade-in image view with BlurHash placeholder

/// An image view that shows the image's BlurHash immediately (decoded by the core, cached),
/// then cross-fades to the real image when it arrives. Images already in memory are set with
/// no fade so recycled cells never flash.
final class FadeImageView: UIImageView {
    private var request: ImageRequest?
    private var blurRequest: ImageRequest?
    private var token = UUID()
    private var currentSpec: ImageSpec?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentMode = .scaleAspectFill
        clipsToBounds = true
        backgroundColor = Theme.skeleton
        isUserInteractionEnabled = false
        layer.cornerCurve = .continuous
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    convenience init() { self.init(frame: .zero) }

    /// Stops any in-flight callbacks for this view (cell reuse). Leaves the current image alone.
    func cancelLoading() {
        token = UUID()
        request?.cancel(); request = nil
        blurRequest?.cancel(); blurRequest = nil
    }

    func resetForReuse() {
        cancelLoading()
        currentSpec = nil
        image = nil
    }

    /// Shows the spec's image. `pointSize` is the view's display size (converted to pixels via
    /// the screen scale); `blurSize` is the BlurHash decode aspect (e.g. 32×48 for posters).
    func setImage(_ spec: ImageSpec?, pointSize: CGSize, blurSize: CGSize) {
        guard let spec, pointSize.width > 0, pointSize.height > 0 else {
            cancelLoading()
            currentSpec = nil
            image = nil
            return
        }
        if currentSpec == spec, image != nil {
            // Same item: make sure we aren't loading a different size, but don't flash.
            if let cached = ImagePipeline.shared.memoryImage(url: spec.url, pointSize: pointSize) {
                if image !== cached { image = cached }
                return
            }
        }
        cancelLoading()
        let myToken = UUID()
        token = myToken
        currentSpec = spec

        if let cached = ImagePipeline.shared.memoryImage(url: spec.url, pointSize: pointSize) {
            image = cached
            return
        }

        // Placeholder: BlurHash decoded by the core (cached, else async on a utility queue).
        if let hash = spec.hash {
            if let blur = ImagePipeline.shared.blurhashImage(hash: hash, size: blurSize) {
                image = blur
            } else {
                blurRequest = ImagePipeline.shared.blurhash(hash: hash, size: blurSize) { [weak self] image in
                    guard let self, self.token == myToken, let image else { return }
                    self.image = image
                }
            }
        }

        request = ImagePipeline.shared.load(url: spec.url, pointSize: pointSize, priority: .visible) { [weak self] image, fromMemory in
            guard let self, self.token == myToken, let image else { return }
            self.request = nil
            if fromMemory || Motion.reduceMotion {
                self.image = image
            } else {
                UIView.transition(
                    with: self,
                    duration: 0.24,
                    options: [.transitionCrossDissolve, .allowUserInteraction, .beginFromCurrentState]
                ) { self.image = image }
            }
        }
    }
}

// MARK: - Small view helpers

final class ProgressBarView: UIView {
    private let fill = UIView()
    private var ratio: CGFloat = 0

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = Theme.track
        clipsToBounds = true
        isUserInteractionEnabled = false
        fill.backgroundColor = Theme.accent
        addSubview(fill)
    }

    required init?(coder: NSCoder) { fatalError() }

    convenience init() { self.init(frame: .zero) }

    /// Manual layout (no Auto Layout in cells that scroll).
    func setProgress(_ progress: Double?) {
        guard let progress, progress > 0.001 else {
            isHidden = true
            ratio = 0
            return
        }
        isHidden = false
        ratio = CGFloat(min(max(progress, 0.02), 1.0))
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        layer.cornerRadius = bounds.height / 2
        fill.frame = CGRect(x: 0, y: 0, width: bounds.width * ratio, height: bounds.height)
    }
}

final class PillButton: UIButton {
    var onTap: (() -> Void)?

    init(title: String, symbol: String? = nil, filled: Bool = true) {
        super.init(frame: .zero)
        var config = UIButton.Configuration.filled()
        config.baseBackgroundColor = filled ? Theme.accent : Theme.raised
        config.baseForegroundColor = filled ? .white : Theme.text
        config.cornerStyle = .capsule
        config.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 18, bottom: 0, trailing: 18)
        var attributed = AttributedString(title)
        attributed.font = UIFont.systemFont(ofSize: 15, weight: .medium)
        config.attributedTitle = attributed
        if let symbol {
            config.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 13, weight: .semibold))
            config.imagePadding = 6
            config.imagePlacement = .leading
        }
        configuration = config
        titleLabel?.adjustsFontForContentSizeCategory = true
        addTarget(self, action: #selector(tapped), for: .touchUpInside)
    }

    required init?(coder: NSCoder) { fatalError() }

    @objc private func tapped() { onTap?() }

    func setTitle(_ title: String, symbol: String?) {
        var config = configuration ?? .filled()
        config.baseBackgroundColor = config.baseBackgroundColor ?? Theme.accent
        var attributed = AttributedString(title)
        attributed.font = UIFont.systemFont(ofSize: 15, weight: .medium)
        config.attributedTitle = attributed
        if let symbol {
            config.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 13, weight: .semibold))
            config.imagePadding = 6
            config.imagePlacement = .leading
        }
        configuration = config
        accessibilityLabel = title
    }
}

extension UIView {
    func pinEdges(to other: UIView, insets: UIEdgeInsets = .zero) {
        translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            topAnchor.constraint(equalTo: other.topAnchor, constant: insets.top),
            leadingAnchor.constraint(equalTo: other.leadingAnchor, constant: insets.left),
            trailingAnchor.constraint(equalTo: other.trailingAnchor, constant: -insets.right),
            bottomAnchor.constraint(equalTo: other.bottomAnchor, constant: -insets.bottom),
        ])
    }
}
