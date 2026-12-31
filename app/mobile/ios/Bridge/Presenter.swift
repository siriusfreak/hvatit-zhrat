// Where system sheets (pickers, share, the camera) are presented from: the key window of the active scene.

import UIKit

@MainActor
enum Presenter {
    /// The app's key window; with one scene (UIApplicationSupportsMultipleScenes = NO) there is at most one.
    static var keyWindow: UIWindow? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let ordered = scenes.filter { $0.activationState == .foregroundActive }
            + scenes.filter { $0.activationState != .foregroundActive }
        for scene in ordered {
            if let key = scene.keyWindow ?? scene.windows.first(where: \.isKeyWindow) ?? scene.windows.first {
                return key
            }
        }
        return nil
    }

    /// The controllers presented in the key window, bottom up (empty when nothing covers the root).
    static func presented() -> [UIViewController] {
        var stack: [UIViewController] = []
        var next = keyWindow?.rootViewController?.presentedViewController
        while let controller = next {
            stack.append(controller)
            next = controller.presentedViewController
        }
        return stack
    }

    /// Waits until at most `depth` controllers are presented and none is being dismissed (UIKit refuses to
    /// present from a controller on its way out), polling every 50 ms. False when `timeout` passed first.
    static func settle(depth: Int, timeout: TimeInterval) async -> Bool {
        let end = Date().addingTimeInterval(timeout)
        while true {
            let stack = presented()
            if stack.count <= depth, !stack.contains(where: \.isBeingDismissed) { return true }
            if Date() >= end { return false }
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
    }

    /// The topmost presented controller, which is the only one allowed to present another one.
    static func topViewController() throws -> UIViewController {
        guard var top = keyWindow?.rootViewController else {
            throw BridgeError.unavailable(L10n.tr("Приложение сейчас не на экране", "The app isn't on screen right now"))
        }
        while let next = top.presentedViewController, !next.isBeingDismissed {
            top = next
        }
        return top
    }

    /// Presents `controller`, anchoring popovers (iPad) at the centre of the presenting view.
    static func present(_ controller: UIViewController) throws {
        let top = try topViewController()
        if let popover = controller.popoverPresentationController {
            popover.sourceView = top.view
            popover.sourceRect = CGRect(x: top.view.bounds.midX, y: top.view.bounds.midY, width: 1, height: 1)
            popover.permittedArrowDirections = []
        }
        top.present(controller, animated: true)
    }
}
