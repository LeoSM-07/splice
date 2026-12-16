// Formatting + shared layout metrics (pure functions so layout never does work while scrolling).

import UIKit

enum Format {
    /// "1:23" or "1:02:03" for a number of seconds.
    static func clock(_ seconds: Double) -> String {
        guard seconds.isFinite, seconds > 0 else { return "0:00" }
        let total = Int(seconds.rounded(.down))
        let h = total / 3600
        let m = (total % 3600) / 60
        let s = total % 60
        if h > 0 { return String(format: "%d:%02d:%02d", h, m, s) }
        return String(format: "%d:%02d", m, s)
    }

    /// "Resume · 1:23" style button title.
    static func resumeTitle(_ seconds: Double) -> String {
        seconds > 1 ? "Resume · \(clock(seconds))" : "Play"
    }

    static func percentWatched(_ progress: Double) -> String {
        "\(Int((progress * 100).rounded()))% watched"
    }
}

/// Card metrics shared by Home shelves, the library grids, search results and prefetching.
/// Text sizes come from the system text styles so Dynamic Type stays in sync with the cells.
enum CardMetrics {
    static func titleFont() -> UIFont { Theme.font(.footnote) }
    static func subFont() -> UIFont { Theme.font(.caption2) }

    /// Heights of the two text lines under a poster of width `width`.
    static func textBlockHeight(width: CGFloat) -> CGFloat {
        let titleLine = ceil(titleFont().lineHeight)
        let subLine = ceil(subFont().lineHeight)
        let raw = 8 + titleLine * 2 + 3 + subLine + 2
        return min(raw, 140)
    }

    static func height(width: CGFloat) -> CGFloat {
        ceil(width * 1.5) + textBlockHeight(width: width)
    }

    /// Width of one home-shelf card for a container width.
    static func shelfCardWidth(containerWidth: CGFloat) -> CGFloat {
        containerWidth >= 600 ? 158 : 132
    }

    /// Movies / Shows / Search grid: 3 columns on a phone, more on iPad / landscape.
    static func gridColumns(containerWidth: CGFloat) -> Int {
        max(2, Int(containerWidth / 130))
    }

    static func gridItemWidth(containerWidth: CGFloat) -> CGFloat {
        let cols = gridColumns(containerWidth: containerWidth)
        let inset: CGFloat = 16
        let gap: CGFloat = 12
        let avail = containerWidth - inset * 2 - gap * CGFloat(cols - 1)
        return floor(avail / CGFloat(cols))
    }

    static func gridItemHeight(containerWidth: CGFloat) -> CGFloat {
        height(width: gridItemWidth(containerWidth: containerWidth))
    }
}
