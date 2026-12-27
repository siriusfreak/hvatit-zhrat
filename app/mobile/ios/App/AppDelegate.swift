// The app delegate: everything that must exist before didFinishLaunching returns, on every launch — also on
// background launches (a BGTask, a notification action, a HealthKit wake) where no scene ever connects.

import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
    ) -> Bool {
        hz_ios_will_finish_launching()
        // Both must be in place before this method returns: BGTaskScheduler refuses later registrations, and a
        // notification tap that launched the app is delivered to the delegate set here.
        BackgroundOps.registerLaunchHandlers()
        NotifyOps.install()
        #if HZ_E2E
        E2E.install()
        #endif
        Log.app.notice("launched, bridge ops: \(Bridge.shared.ops.count)")
        return true
    }

    func application(
        _ application: UIApplication,
        configurationForConnecting connectingSceneSession: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: "Default Configuration", sessionRole: connectingSceneSession.role)
        configuration.delegateClass = SceneDelegate.self
        return configuration
    }

    func applicationWillTerminate(_ application: UIApplication) {
        gpui_ios_will_terminate(nil)
    }
}
