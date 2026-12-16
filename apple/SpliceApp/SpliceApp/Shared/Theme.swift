// Design tokens built on system primitives: semantic system colours and Dynamic Type text styles.
// Typography follows Splice's weight rule: Regular body/labels, Medium for button labels only,
// Semibold for section headings/wordmark, Bold for page titles/detail hero.

import UIKit

enum Motion {
    /// Reduce Motion (system setting, or the UI-test override to exercise the fallback).
    static var reduceMotion: Bool {
        UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.environment["SPLICE_E2E_REDUCE_MOTION"] == "1"
    }
}

enum Theme {
    // System semantic colours (resolve against the app's dark appearance).
    static let bg = UIColor.systemBackground
    static let surface = UIColor.secondarySystemBackground
    static let card = UIColor.secondarySystemBackground
    static let raised = UIColor.tertiarySystemBackground
    static let divider = UIColor.separator
    static let accent = UIColor.tintColor
    static let text = UIColor.label
    static let secondary = UIColor.secondaryLabel
    static let tertiary = UIColor.tertiaryLabel
    static let danger = UIColor.systemRed
    static let skeleton = UIColor.tertiarySystemFill
    static let placeholder = UIColor.secondarySystemFill
    // Overlays drawn on top of artwork (not a background colour).
    static let posterTrack = UIColor(white: 1, alpha: 0.3)
    static let posterFill = UIColor.white

    /// A Dynamic Type font for a system text style, optionally with a weight.
    static func font(_ textStyle: UIFont.TextStyle, _ weight: UIFont.Weight = .regular) -> UIFont {
        let base = UIFont.preferredFont(forTextStyle: textStyle)
        let metrics = UIFontMetrics(forTextStyle: textStyle)
        return metrics.scaledFont(for: UIFont.systemFont(ofSize: base.pointSize, weight: weight))
    }

    static func styleLabel(_ label: UILabel, font: UIFont, color: UIColor = Theme.text, lines: Int = 1) {
        label.font = font
        label.textColor = color
        label.numberOfLines = lines
        label.adjustsFontForContentSizeCategory = true
        label.lineBreakMode = lines == 1 ? .byTruncatingTail : .byWordWrapping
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

/// Thin playback progress bar drawn over artwork (manual layout: no Auto Layout in cells).
final class ProgressBarView: UIView {
    private let fill = UIView()
    private var ratio: CGFloat = 0

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = Theme.posterTrack
        clipsToBounds = true
        isUserInteractionEnabled = false
        fill.backgroundColor = Theme.posterFill
        addSubview(fill)
    }

    required init?(coder: NSCoder) { fatalError() }

    convenience init() { self.init(frame: .zero) }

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

/// Standard filled/gray pill button using UIButton.Configuration.
final class PillButton: UIButton {
    var onTap: (() -> Void)?

    init(title: String, symbol: String? = nil, filled: Bool = true) {
        super.init(frame: .zero)
        var config = filled ? UIButton.Configuration.filled() : UIButton.Configuration.gray()
        config.cornerStyle = .capsule
        config.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 18, bottom: 10, trailing: 18)
        configuration = config
        setTitle(title, symbol: symbol)
        addTarget(self, action: #selector(tapped), for: .touchUpInside)
    }

    required init?(coder: NSCoder) { fatalError() }

    @objc private func tapped() { onTap?() }

    func setTitle(_ title: String, symbol: String?) {
        var config = configuration ?? .filled()
        var attributed = AttributedString(title)
        attributed.font = Theme.font(.body, .medium)
        config.attributedTitle = attributed
        if let symbol {
            config.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(textStyle: .body))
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
