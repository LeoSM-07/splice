// Shared UIKit cells and supplementary views: poster cards, shelf headers and state views.

import UIKit

/// A poster card (2:3 artwork, two-line title, subtitle, optional progress bar).
/// Fixed-frame layout: no Auto Layout work while scrolling.
final class MediaCardCell: UICollectionViewCell {
    static let reuseIdentifier = "MediaCardCell"

    let imageView = FadeImageView()
    private let titleLabel = UILabel()
    private let subLabel = UILabel()
    private let progressBar = ProgressBarView()

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.backgroundColor = .clear
        contentView.clipsToBounds = false
        imageView.layer.cornerRadius = 8
        contentView.addSubview(imageView)
        Theme.styleLabel(titleLabel, font: Theme.font(13, .regular, textStyle: .subheadline), lines: 2)
        Theme.styleLabel(subLabel, font: Theme.font(11, .regular, textStyle: .caption1), color: Theme.secondary, lines: 1)
        contentView.addSubview(titleLabel)
        contentView.addSubview(subLabel)
        contentView.addSubview(progressBar)
        isAccessibilityElement = true
        accessibilityTraits = .button
    }

    required init?(coder: NSCoder) { fatalError() }

    override func prepareForReuse() {
        super.prepareForReuse()
        imageView.resetForReuse()
        titleLabel.text = nil
        subLabel.text = nil
        accessibilityLabel = nil
    }

    /// Lays out and configures the card for a fixed width. `cardWidth` comes from the layout.
    func configure(item: Item, server: String, cardWidth: CGFloat, actionHint: String = "Shows details") {
        let posterHeight = ceil(cardWidth * 1.5)
        let titleLine = ceil(Theme.scaledValue(13, textStyle: .subheadline) * 1.25)
        let subLine = ceil(Theme.scaledValue(11, textStyle: .caption1) * 1.3)
        imageView.frame = CGRect(x: 0, y: 0, width: cardWidth, height: posterHeight)
        let titleHeight = min(titleLine * 2, 64)
        titleLabel.frame = CGRect(x: 0, y: posterHeight + 8, width: cardWidth, height: titleHeight)
        subLabel.frame = CGRect(x: 0, y: titleLabel.frame.maxY + 3, width: cardWidth, height: subLine)
        progressBar.frame = CGRect(x: 8, y: posterHeight - 14, width: cardWidth - 16, height: 4)

        // Some servers omit SeriesName on episode summary items; fall back to the episode line.
        let hasTitle = !item.title.isEmpty
        let displayTitle = hasTitle ? item.title : item.sub
        let displaySub = hasTitle ? item.sub : ""
        titleLabel.text = displayTitle
        subLabel.text = displaySub
        subLabel.isHidden = displaySub.isEmpty
        progressBar.setProgress(item.progress)
        imageView.setImage(
            MediaImage.poster(server: server, item: item),
            pointSize: CGSize(width: cardWidth, height: posterHeight),
            blurSize: CGSize(width: 32, height: 48)
        )

        var label = displayTitle
        if !displaySub.isEmpty { label += ", \(displaySub)" }
        if let progress = item.progress, progress > 0.001 {
            label += ", \(Format.percentWatched(progress))"
        } else if item.played {
            label += ", played"
        }
        if item.isEpisode { label += ", episode" }
        accessibilityLabel = label
        accessibilityHint = actionHint
        accessibilityIdentifier = "card.\(item.id)"
    }
}

/// Section title for shelves and search result groups.
final class ShelfHeaderView: UICollectionReusableView {
    static let reuseIdentifier = "ShelfHeaderView"
    static let height: CGFloat = 46
    private let label = UILabel()

    override init(frame: CGRect) {
        super.init(frame: frame)
        Theme.styleLabel(label, font: Theme.font(20, .semibold, textStyle: .title3), lines: 1)
        label.accessibilityTraits = .header
        addSubview(label)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        let height = min(bounds.height - 6, ceil(label.font.lineHeight * 1.4) + 10)
        label.frame = CGRect(x: 16, y: max(0, bounds.height - height - 4), width: bounds.width - 32, height: height)
    }

    func configure(title: String) {
        label.text = title
        accessibilityLabel = title
    }
}

/// Centered status view used for loading, empty and error states.
final class StatusView: UIView {
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let label = UILabel()
    private let button = UIButton(type: .system)
    private var onRetry: (() -> Void)?

    init(message: String, showSpinner: Bool = false, retryTitle: String? = nil, onRetry: (() -> Void)? = nil) {
        super.init(frame: .zero)
        self.onRetry = onRetry
        backgroundColor = .clear
        translatesAutoresizingMaskIntoConstraints = false

        label.text = message
        label.textAlignment = .center
        Theme.styleLabel(label, font: Theme.font(15, .regular, textStyle: .body), color: Theme.secondary, lines: 0)

        let stack = UIStackView(arrangedSubviews: [spinner, label])
        stack.axis = .vertical
        stack.alignment = .center
        stack.spacing = 12
        if let retryTitle {
            button.setTitle(retryTitle, for: .normal)
            button.setTitleColor(Theme.accent, for: .normal)
            button.titleLabel?.font = Theme.font(15, .medium, textStyle: .body)
            button.addTarget(self, action: #selector(retryTapped), for: .touchUpInside)
            stack.addArrangedSubview(button)
        }
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.leadingAnchor.constraint(greaterThanOrEqualTo: leadingAnchor, constant: 32),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -32),
        ])
        spinner.color = Theme.secondary
        if showSpinner { spinner.startAnimating() } else { spinner.isHidden = true }
        isAccessibilityElement = false
        label.accessibilityTraits = showSpinner ? .updatesFrequently : []
    }

    required init?(coder: NSCoder) { fatalError() }

    @objc private func retryTapped() { onRetry?() }
}
