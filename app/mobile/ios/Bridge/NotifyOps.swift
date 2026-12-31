// notify.* — local notifications (ADR A15): Rust plans the next 48 hours and hands the whole plan over; each
// notify.schedule replaces everything pending. Taps and actions come back as `notification` events.

import UIKit
import UserNotifications

enum NotifyOps {
    /// iOS keeps the 64 soonest requests per app; a few stay free for notify.show.
    static let maxScheduled = 60
    /// Beyond this many pending requests iOS silently drops the ones that fire last.
    static let systemLimit = 64
    static let categories = ["reminder", "drafts", "summary", "water", "weight"]

    static func register(_ table: inout [String: Bridge.Handler]) {
        table["notify.status"] = { _ in await status() }
        table["notify.request"] = { _ in try await request() }
        table["notify.schedule"] = { args in try await schedule(args) }
        table["notify.show"] = { args in try await show(args) }
        table["notify.cancel_all"] = { _ in cancelAll() }
        table["notify.badge"] = { args in try await badge(args) }
    }

    static var center: UNUserNotificationCenter { .current() }

    /// AppDelegate, before didFinishLaunching returns: otherwise the tap that launched the app is lost.
    static func install() {
        center.delegate = NotificationDelegate.shared
        registerCategories()
    }

    /// The categories and the «Записать все» action, in the language of L10n (the stored choice: they are
    /// registered before Rust runs, and again when `app.set_language` changes it).
    static func registerCategories() {
        // Handled without opening the app (Rust confirms the drafts the notification named), behind the passcode:
        // it writes to the diary.
        let confirm = UNNotificationAction(
            identifier: "confirm_all",
            title: L10n.tr("Записать все", "Log all"),
            options: [.authenticationRequired],
            icon: UNNotificationActionIcon(systemImageName: "checkmark.circle")
        )
        let set = Set(categories.map { id in
            UNNotificationCategory(
                identifier: id,
                actions: id == "drafts" ? [confirm] : [],
                intentIdentifiers: [],
                options: [.customDismissAction]
            )
        })
        center.setNotificationCategories(set)
    }

    static func name(_ status: UNAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: return "not_determined"
        case .denied: return "denied"
        case .authorized, .ephemeral: return "authorized"
        case .provisional: return "provisional"
        @unknown default: return "denied"
        }
    }

    static func status() async -> JSONObject {
        ["status": name(await center.notificationSettings().authorizationStatus)]
    }

    static func request() async throws -> JSONObject {
        do {
            _ = try await center.requestAuthorization(options: [.alert, .badge, .sound])
        } catch {
            throw map(error)
        }
        return await status()
    }

    struct Item {
        let id: String
        let at: Date
        let content: UNMutableNotificationContent
    }

    static func item(_ args: Args) throws -> Item {
        let id = try args.string("id")
        guard !id.isEmpty else { throw BridgeError.invalidArgs(L10n.tr("Пустой id уведомления", "Empty notification id")) }
        let content = UNMutableNotificationContent()
        content.title = try args.string("title")
        content.body = args.optionalString("body") ?? ""
        let category = args.optionalString("category") ?? "reminder"
        content.categoryIdentifier = category
        content.threadIdentifier = args.optionalString("thread") ?? category
        content.sound = .default
        content.userInfo = ["id": id, "payload": args.optionalString("payload") ?? "", "category": category]
        content.interruptionLevel = .active
        return Item(id: id, at: Date(ms: try args.int64("at_ms", default: 0)), content: content)
    }

    /// The plan goes in before the previous one goes out, so a failure never leaves the app without reminders:
    /// an add with an id that is pending replaces that request in place; the previous plan's other requests are
    /// removed only once every new one is in, and a failed add puts the previous plan back. The stale ones go
    /// first only when both plans together would pass the system's 64 (it would drop the latest new ones).
    static func schedule(_ args: Args) async throws -> JSONObject {
        // Validate everything first: a bad item must not touch the schedule that is already there.
        let now = Date()
        let items = Array(
            try args.objects("items").map(NotifyOps.item)
                .filter { $0.at > now }
                .sorted { $0.at < $1.at }
                .prefix(maxScheduled)
        )
        // Provisional (quiet) permission counts as allowed: phones deliver to Notification Center. Where the
        // system still refuses the adds (UNErrorDomain 2003, seen in the iOS 27.3 simulator), the rollback keeps
        // the previous plan and the answer is `denied`.
        try await requireAllowed()
        let before = await center.pendingNotificationRequests()
        let wanted = Set(items.map(\.id))
        // The plan is what has a calendar trigger; a notify.show that is still on its way is not part of it.
        let stale = before.filter { $0.trigger is UNCalendarNotificationTrigger && !wanted.contains($0.identifier) }
            .map(\.identifier)
        let roomFirst = Set(before.map(\.identifier)).union(wanted).count > systemLimit
        if roomFirst {
            center.removePendingNotificationRequests(withIdentifiers: stale)
        }
        var added: [String] = []
        for item in items {
            do {
                try await center.add(request(for: item))
            } catch {
                await rollback(to: before, added: added, removed: roomFirst ? stale : [])
                throw map(error)
            }
            added.append(item.id)
        }
        if !roomFirst {
            center.removePendingNotificationRequests(withIdentifiers: stale)
        }
        return ["scheduled": added.count]
    }

    static func request(for item: Item) -> UNNotificationRequest {
        var components = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute, .second], from: item.at)
        components.timeZone = TimeZone.current
        let trigger = UNCalendarNotificationTrigger(dateMatching: components, repeats: false)
        return UNNotificationRequest(identifier: item.id, content: item.content, trigger: trigger)
    }

    /// After a failed add: the requests of the new plan that were not pending before go, and the previous ones
    /// that the new plan replaced (or that were removed to make room) come back, as far as iOS accepts them.
    private static func rollback(to before: [UNNotificationRequest], added: [String], removed: [String]) async {
        let previous = Set(before.map(\.identifier))
        center.removePendingNotificationRequests(withIdentifiers: added.filter { !previous.contains($0) })
        let restore = Set(added).union(removed)
        var failed = 0
        for request in before where restore.contains(request.identifier) {
            do {
                try await center.add(request)
            } catch {
                failed += 1
            }
        }
        Log.bridge.error("notify.schedule failed after \(added.count) of the new requests; previous plan restored, \(failed) of \(restore.count) refused")
    }

    static func show(_ args: Args) async throws -> JSONObject {
        let now = try NotifyOps.item(try args.object("item"))
        try await requireAllowed()
        do {
            try await center.add(UNNotificationRequest(identifier: now.id, content: now.content, trigger: nil))
        } catch {
            throw map(error)
        }
        return [:]
    }

    static func cancelAll() -> JSONObject {
        center.removeAllPendingNotificationRequests()
        center.removeAllDeliveredNotifications()
        return [:]
    }

    static func badge(_ args: Args) async throws -> JSONObject {
        let count = max(0, try args.int("count"))
        do {
            try await center.setBadgeCount(count)
        } catch {
            throw map(error)
        }
        return [:]
    }

    /// Adding a request without permission fails with an undocumented code (UNErrorDomain 2003 "Source is not
    /// authorized"), so the status is checked first and the answer is a clear `denied`.
    static func requireAllowed() async throws {
        switch await center.notificationSettings().authorizationStatus {
        case .authorized, .provisional, .ephemeral: return
        case .notDetermined: throw BridgeError.denied(L10n.tr("Уведомления ещё не разрешены", "Notifications aren't allowed yet"))
        default: throw BridgeError.denied(L10n.tr("Уведомления выключены: их можно включить в настройках", "Notifications are off: you can turn them on in Settings"))
        }
    }

    static func map(_ error: Error) -> Error {
        let ns = error as NSError
        // 1 = notificationsNotAllowed; 2003 = the notification store refused the app as a source (seen with
        // provisional authorization in the iOS 27.3 simulator).
        if ns.domain == UNErrorDomain, ns.code == UNError.Code.notificationsNotAllowed.rawValue || ns.code == 2003 {
            return BridgeError.denied(L10n.tr("Уведомления не разрешены: их можно включить в настройках", "Notifications aren't allowed: you can turn them on in Settings"))
        }
        return error
    }
}

/// UNUserNotificationCenter's delegate: banners while the app is open, taps and actions to Rust. The completion
/// handler variants, each completion on the main queue: after an action that woke the app in the background,
/// UIKit's part of the completion updates the app's snapshot and asserts the main thread (the async variants
/// complete on whatever executor the method ended on, and that crashed the app after «Записать все»).
final class NotificationDelegate: NSObject, UNUserNotificationCenterDelegate {
    static let shared = NotificationDelegate()
    /// Of the ~30 s iOS gives an action in the background.
    static let actionBudget: TimeInterval = 25

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        Log.app.notice("notification \(notification.request.identifier, privacy: .public) shown while the app is open")
        DispatchQueue.main.async { completionHandler([.banner, .list, .sound]) }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let request = response.notification.request
        let info = request.content.userInfo
        let action: String
        switch response.actionIdentifier {
        case UNNotificationDefaultActionIdentifier: action = "open"
        case UNNotificationDismissActionIdentifier: action = "dismiss"
        default: action = response.actionIdentifier
        }
        Log.app.notice("notification \(request.identifier, privacy: .public): \(action, privacy: .public)")
        let payload = (info["payload"] as? String) ?? ""
        // «Записать все» is handled in exactly one place. With a scene in front, by the app's UI: the event
        // below (hz-core `Core::handle_event`). Without one (the lock screen launched or woke the app in the
        // background), by Rust right here, and then no event follows: the UI's first subscription receives the
        // events that waited for it and would confirm the same drafts a second time. iOS keeps the process alive
        // until the completion, so it comes when Rust is done (hz_ios_bg_done) or the budget is spent.
        if action == "confirm_all", !AppState.isForeground {
            BackgroundRuns.shared.run(timeout: Self.actionBudget, { token in
                action.withCString { a in payload.withCString { p in hz_ios_notification_action(a, p, token) } }
            }, then: { ok in
                Log.app.notice("notification action confirm_all handled in the background, ok \(ok)")
                DispatchQueue.main.async(execute: completionHandler)
            })
            return
        }
        Events.post("notification", [
            "id": (info["id"] as? String) ?? request.identifier,
            "payload": payload,
            "action": action,
        ])
        DispatchQueue.main.async(execute: completionHandler)
    }
}
