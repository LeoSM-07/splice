// Shared-element poster transition between a card grid/shelf and the detail page.
// Push: the tapped card's poster flies into the detail page's poster slot while the page
// fades in; pop: the poster flies back to its cell and the detail page fades out. The pop is
// interactive and reversible via a left-edge pan (UIPercentDrivenInteractiveTransition).
// Reduce Motion → plain cross-fade.

import UIKit

protocol ZoomTransitionSource: AnyObject {
    /// The on-screen frame (in `container` coordinates) of the image view for `itemID`, or nil
    /// when that item is not currently visible.
    func zoomSourceFrame(itemID: String, in container: UIView) -> (frame: CGRect, cornerRadius: CGFloat)?
}

final class ZoomTransitionCoordinator: NSObject, UINavigationControllerDelegate {
    static let shared = ZoomTransitionCoordinator()
    private var interaction: ZoomPercentDriver?

    func navigationController(
        _ navigationController: UINavigationController,
        animationControllerFor operation: UINavigationController.Operation,
        from fromVC: UIViewController,
        to toVC: UIViewController
    ) -> UIViewControllerAnimatedTransitioning? {
        if operation == .push, let detail = toVC as? DetailViewController {
            return ZoomAnimator(operation: .push, detail: detail)
        }
        if operation == .pop, let detail = fromVC as? DetailViewController {
            return ZoomAnimator(operation: .pop, detail: detail)
        }
        return nil
    }

    func navigationController(
        _ navigationController: UINavigationController,
        interactionControllerFor animationController: UIViewControllerAnimatedTransitioning
    ) -> UIViewControllerInteractiveTransitioning? {
        interaction
    }

    /// Starts an interactive pop driven by the detail page's edge pan gesture.
    func beginInteractivePop(in navigationController: UINavigationController) {
        guard interaction == nil, navigationController.viewControllers.count > 1 else { return }
        let driver = ZoomPercentDriver()
        interaction = driver
        navigationController.popViewController(animated: true)
    }

    func update(progress: CGFloat) {
        interaction?.update(min(max(progress, 0), 1))
    }

    func finish() {
        interaction?.finish()
    }

    func cancel() {
        interaction?.cancel()
    }

    fileprivate func transitionFinished() {
        interaction = nil
    }
}

final class ZoomPercentDriver: UIPercentDrivenInteractiveTransition {
    override init() {
        super.init()
        completionCurve = .easeInOut
    }
}

final class ZoomAnimator: NSObject, UIViewControllerAnimatedTransitioning {
    enum Operation { case push, pop }

    private let operation: Operation
    private weak var detail: DetailViewController?

    init(operation: Operation, detail: DetailViewController) {
        self.operation = operation
        self.detail = detail
    }

    func transitionDuration(using transitionContext: UIViewControllerContextTransitioning?) -> TimeInterval {
        if let slow = ProcessInfo.processInfo.environment["SPLICE_E2E_SLOW_ZOOM"], let seconds = Double(slow), seconds > 0 {
            return seconds
        }
        return Motion.reduceMotion ? 0.24 : 0.38
    }

    func animateTransition(using ctx: UIViewControllerContextTransitioning) {
        switch operation {
        case .push: animatePush(ctx)
        case .pop: animatePop(ctx)
        }
    }

    // MARK: Push

    private func animatePush(_ ctx: UIViewControllerContextTransitioning) {
        let container = ctx.containerView
        guard let fromVC = ctx.viewController(forKey: .from),
              let toVC = ctx.viewController(forKey: .to) as? DetailViewController else {
            ctx.completeTransition(false)
            return
        }
        let finalFrame = ctx.finalFrame(for: toVC)
        toVC.loadViewIfNeeded()
        toVC.view.frame = finalFrame
        toVC.view.layoutIfNeeded()

        if Motion.reduceMotion {
            toVC.view.alpha = 0
            container.addSubview(toVC.view)
            UIView.animate(withDuration: transitionDuration(using: ctx)) {
                toVC.view.alpha = 1
            } completion: { _ in
                ctx.completeTransition(!ctx.transitionWasCancelled)
            }
            return
        }

        guard let source = (fromVC as? ZoomTransitionSource)?.zoomSourceFrame(itemID: toVC.transitionItemID, in: container) else {
            // Source cell scrolled away / unknown: cross-fade.
            toVC.view.alpha = 0
            container.addSubview(toVC.view)
            UIView.animate(withDuration: 0.25) {
                toVC.view.alpha = 1
            } completion: { _ in
                ctx.completeTransition(!ctx.transitionWasCancelled)
            }
            return
        }

        let target = toVC.posterFrame(in: container)
        let snapshot = makeSnapshot(image: toVC.posterImageView.image, frame: source.frame, cornerRadius: source.cornerRadius)
        toVC.posterImageView.alpha = 0
        toVC.view.alpha = 0
        container.addSubview(toVC.view)
        container.addSubview(snapshot)
        toVC.setTransitionOverlayHidden(false)

        UIView.animate(
            withDuration: transitionDuration(using: ctx),
            delay: 0,
            options: [.curveEaseInOut, .beginFromCurrentState, .allowUserInteraction]
        ) {
            snapshot.frame = target
            snapshot.layer.cornerRadius = toVC.posterCornerRadius
            toVC.view.alpha = 1
        } completion: { _ in
            let cancelled = ctx.transitionWasCancelled
            snapshot.removeFromSuperview()
            toVC.posterImageView.alpha = 1
            toVC.view.alpha = 1
            toVC.setTransitionOverlayHidden(true)
            ctx.completeTransition(!cancelled)
            ZoomTransitionCoordinator.shared.transitionFinished()
        }
    }

    // MARK: Pop

    private func animatePop(_ ctx: UIViewControllerContextTransitioning) {
        let container = ctx.containerView
        guard let fromVC = ctx.viewController(forKey: .from) as? DetailViewController,
              let toVC = ctx.viewController(forKey: .to) else {
            ctx.completeTransition(false)
            return
        }
        toVC.view.frame = ctx.finalFrame(for: toVC)

        if Motion.reduceMotion {
            toVC.view.alpha = 0
            container.insertSubview(toVC.view, belowSubview: fromVC.view)
            UIView.animate(withDuration: transitionDuration(using: ctx)) {
                toVC.view.alpha = 1
                fromVC.view.alpha = 0
            } completion: { _ in
                fromVC.view.alpha = 1
                ctx.completeTransition(!ctx.transitionWasCancelled)
            }
            return
        }

        container.insertSubview(toVC.view, belowSubview: fromVC.view)
        let start = fromVC.posterFrame(in: container)
        let snapshot = makeSnapshot(image: fromVC.posterImageView.image, frame: start, cornerRadius: fromVC.posterCornerRadius)
        fromVC.posterImageView.alpha = 0
        container.addSubview(snapshot)

        let destination = (toVC as? ZoomTransitionSource)?.zoomSourceFrame(itemID: fromVC.transitionItemID, in: container)
        let endFrame = destination?.frame ?? start
        let endRadius = destination?.cornerRadius ?? fromVC.posterCornerRadius
        let hadDestination = destination != nil

        UIView.animate(
            withDuration: transitionDuration(using: ctx),
            delay: 0,
            options: [.curveEaseInOut, .beginFromCurrentState, .allowUserInteraction]
        ) {
            snapshot.frame = endFrame
            snapshot.layer.cornerRadius = endRadius
            snapshot.alpha = hadDestination ? 1 : 0
            fromVC.view.alpha = 0
        } completion: { _ in
            let cancelled = ctx.transitionWasCancelled
            snapshot.removeFromSuperview()
            fromVC.posterImageView.alpha = 1
            fromVC.view.alpha = 1
            ctx.completeTransition(!cancelled)
            ZoomTransitionCoordinator.shared.transitionFinished()
        }
    }

    private func makeSnapshot(image: UIImage?, frame: CGRect, cornerRadius: CGFloat) -> UIImageView {
        let view = UIImageView(image: image)
        view.contentMode = .scaleAspectFill
        view.clipsToBounds = true
        view.frame = frame
        view.layer.cornerRadius = cornerRadius
        view.layer.cornerCurve = .continuous
        view.backgroundColor = Theme.skeleton
        view.isUserInteractionEnabled = false
        return view
    }
}
