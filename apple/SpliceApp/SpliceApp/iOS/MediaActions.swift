// Context-menu actions and navigation helpers shared by Home, Movies/Shows and Search.
// Cards get a standard UIContextMenu (long-press) with Play / Go to Series / View Details.

import UIKit

extension UIViewController {
    /// Standard push of a detail page (with the system zoom transition on iOS 18+).
    func openDetail(for item: Item, preferredSeasonID: String? = nil) {
        let detail: DetailViewController
        if item.isEpisode, let seriesID = item.seriesId {
            detail = DetailViewController(
                itemID: seriesID,
                kind: "Series",
                initialItem: item,
                preferredSeasonID: preferredSeasonID ?? item.seasonId
            )
        } else {
            detail = DetailViewController(itemID: item.id, kind: item.kind, initialItem: item)
        }
        navigationController?.pushViewController(detail, animated: true)
    }

    /// Presents the system AVPlayerViewController full screen.
    func presentPlayer(sessionJSON: String, itemID: String, title: String, subtitle: String, resume: Double) {
        let player = SplicePlayerViewController(
            sessionJSON: sessionJSON,
            itemID: itemID,
            title: title,
            subtitle: subtitle,
            resume: resume
        )
        player.modalPresentationStyle = .fullScreen
        present(player, animated: true)
    }

    /// Plays a movie or episode straight from a card / context menu.
    func playItemFromCard(_ item: Item) {
        guard let sessionJSON = AppState.shared.sessionJSON else { return }
        let isEpisode = item.isEpisode
        let displayTitle = item.title.isEmpty ? item.sub : item.title
        let title = isEpisode ? displayTitle : item.title
        let subtitle = isEpisode ? (item.title.isEmpty ? "" : item.sub) : item.sub
        presentPlayer(
            sessionJSON: sessionJSON,
            itemID: item.id,
            title: title,
            subtitle: subtitle,
            resume: max(0, item.position)
        )
    }
}

/// The long-press menu for a poster card.
func makeMediaContextMenu(for item: Item, owner: UIViewController) -> UIContextMenuConfiguration {
    UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak owner] _ in
        var actions: [UIMenuElement] = []
        if item.isMovie || item.isEpisode {
            actions.append(UIAction(title: "Play", image: UIImage(systemName: "play.fill")) { _ in
                owner?.playItemFromCard(item)
            })
        }
        if item.isEpisode, item.seriesId != nil {
            actions.append(UIAction(title: "Go to Series", image: UIImage(systemName: "tv")) { _ in
                owner?.openDetail(for: item)
            })
        }
        actions.append(UIAction(title: "View Details", image: UIImage(systemName: "info.circle")) { _ in
            owner?.openDetail(for: item)
        })
        return UIMenu(title: item.title.isEmpty ? item.sub : item.title, children: actions)
    }
}

/// Implemented by the poster grids and Home so the system zoom transition can find the tapped
/// card's image view.
protocol ZoomSourceProviding: AnyObject {
    func zoomSourceView(for itemID: String) -> UIView?
}
