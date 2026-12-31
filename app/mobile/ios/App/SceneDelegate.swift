// The scene delegate (the UIScene life cycle is mandatory for apps built with the iOS 27 SDK): the window with
// gpui embedded in it, the scene life cycle forwarded to gpui and to Rust, and incoming links.

import UIKit

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let host = HostViewController()
        let window = HZWindow(windowScene: windowScene)
        window.rootViewController = host
        window.backgroundColor = Chrome.shared.background
        self.window = window
        window.makeKeyAndVisible()
        if let controller = GPUIRuntime.shared.start() {
            host.embed(controller)
        }
        // A cold start from a link: the URLs come with the connection, not through openURLContexts.
        DeepLinks.open(connectionOptions.urlContexts.map(\.url))
        for activity in connectionOptions.userActivities {
            DeepLinks.open(activity)
        }
    }

    func scene(_ scene: UIScene, openURLContexts URLContexts: Set<UIOpenURLContext>) {
        DeepLinks.open(URLContexts.map(\.url))
    }

    func scene(_ scene: UIScene, continue userActivity: NSUserActivity) {
        DeepLinks.open(userActivity)
    }

    func sceneWillEnterForeground(_ scene: UIScene) {
        AppState.isForeground = true
        gpui_ios_will_enter_foreground(nil)
        GPUIRuntime.shared.resumeFrames()
        Events.lifecycle("foreground")
    }

    func sceneDidBecomeActive(_ scene: UIScene) {
        gpui_ios_did_become_active(nil)
        GPUIRuntime.shared.resumeFrames()
    }

    func sceneWillResignActive(_ scene: UIScene) {
        gpui_ios_will_resign_active(nil)
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        AppState.isForeground = false
        gpui_ios_did_enter_background(nil)
        // No GPU work in the background (Metal refuses it); the display link comes back with the foreground.
        GPUIRuntime.shared.stopFrames()
        Events.lifecycle("background")
    }

    func sceneDidDisconnect(_ scene: UIScene) {
        // The system may release a background scene; gpui keeps running and the next scene adopts its view.
        GPUIRuntime.shared.stopFrames()
        window = nil
    }
}

/// The app's window: the system's shake gesture (motion events go up the responder chain when gpui's view does not
/// take them) becomes the `shake` event of «Сообщить о проблеме» while `app.shake` is on (ADR-0006 §5.1).
final class HZWindow: UIWindow {
    override func motionEnded(_ motion: UIEvent.EventSubtype, with event: UIEvent?) {
        if motion == .motionShake, Shake.enabled, AppState.isForeground {
            Events.post("shake")
            return
        }
        super.motionEnded(motion, with: event)
    }
}

/// Links into the app: custom-scheme URLs (`ru.siriusfrk.hvatit:/link?code=…`), universal links (once the
/// associated domain is signed in) and OAuth redirects that missed their ASWebAuthenticationSession. They go to
/// Rust only, not to gpui-mobile's `gpui_ios_handle_open_url`: that logs the whole URL (import and authorization
/// codes) to the unified log, and nothing reads its deeplink store.
enum DeepLinks {
    @MainActor
    static func open(_ urls: [URL]) {
        for url in urls { open(url) }
    }

    @MainActor
    static func open(_ activity: NSUserActivity) {
        if activity.activityType == NSUserActivityTypeBrowsingWeb, let url = activity.webpageURL {
            open(url)
        }
    }

    @MainActor
    static func open(_ url: URL) {
        let text = url.absoluteString
        if url.path.hasPrefix("/oauth2/callback") {
            switch AuthSession.shared.deliver(url) {
            case .delivered:
                return
            case .foreign:
                // Another app opened our callback with a `state` that is not the pending login's: redeeming it
                // would only fail that login.
                Log.app.notice("an OAuth redirect that is not the pending login's was ignored")
                return
            case .nobodyWaits:
                Events.post("auth_redirect", ["url": text])
                return
            }
        }
        Events.post("deeplink", ["url": text])
    }
}
