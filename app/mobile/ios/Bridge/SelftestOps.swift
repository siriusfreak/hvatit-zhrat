// The bridge selftest's private ops (hz-mobile `selftest.rs`), registered only when the app was launched with
// `-hz-selftest`, `-hz-selftest-full` or HZ_SELFTEST: not part of BRIDGE.md. The test replaces the app's whole
// reminder plan (notify.schedule, notify.cancel_all) and its background requests (bg.cancel), so
// `selftest.snapshot` keeps a copy first and `selftest.restore` puts it back at the end, unless the app planned
// anew meanwhile (a request of its own is pending again): that plan is newer than the copy and stays.

import BackgroundTasks
import Foundation
import UserNotifications

enum Selftest {
    /// `-hz-selftest` / HZ_SELFTEST=1 and `-hz-selftest-full` / HZ_SELFTEST=full (hz-mobile `selftest.rs`).
    static var requested: Bool {
        let arguments = ProcessInfo.processInfo.arguments
        let env = ProcessInfo.processInfo.environment["HZ_SELFTEST"] ?? ""
        return arguments.contains("-hz-selftest") || arguments.contains("-hz-selftest-full") || env == "1" || env == "full"
    }

    /// The test's own notifications (`hz-selftest`, `hz-selftest-1`, `hz-selftest-now`, …).
    static func isOwn(_ identifier: String) -> Bool {
        identifier.hasPrefix("hz-selftest")
    }
}

enum SelftestOps {
    static func register(_ table: inout [String: Bridge.Handler]) {
        guard Selftest.requested else { return }
        table["selftest.snapshot"] = { _ in await SelftestSnapshot.shared.take() }
        table["selftest.restore"] = { _ in try await SelftestSnapshot.shared.restore() }
    }
}

actor SelftestSnapshot {
    static let shared = SelftestSnapshot()

    private var notifications: [UNNotificationRequest]?
    private var tasks: [BGTaskRequest] = []

    func take() async -> JSONObject {
        let pending = await NotifyOps.center.pendingNotificationRequests().filter { !Selftest.isOwn($0.identifier) }
        let tasks = await BGTaskScheduler.shared.pendingTaskRequests()
        notifications = pending
        self.tasks = tasks
        return [
            "notifications": pending.count,
            "tasks": tasks.count,
            "ids": pending.map(\.identifier).sorted(),
            "task_ids": tasks.map(\.identifier).sorted(),
        ]
    }

    func restore() async throws -> JSONObject {
        guard let saved = notifications else {
            throw BridgeError.notFound(L10n.tr("Восстанавливать нечего: снимок не делали", "Nothing to restore: no snapshot was taken"))
        }
        notifications = nil
        var result: JSONObject = ["notifications_saved": saved.count, "tasks_saved": tasks.count]

        let center = NotifyOps.center
        var restored = 0, expired = 0, failed = 0
        if await center.pendingNotificationRequests().contains(where: { !Selftest.isOwn($0.identifier) }) {
            result["newer_plan"] = true
        } else {
            let now = Date()
            // Only the plan (calendar triggers): an immediate request re-added would show a second time.
            for request in saved {
                guard let trigger = request.trigger as? UNCalendarNotificationTrigger else { continue }
                guard let next = trigger.nextTriggerDate(), next > now else {
                    expired += 1
                    continue
                }
                do {
                    try await center.add(request)
                    restored += 1
                } catch {
                    failed += 1
                    Log.bridge.error("selftest.restore: \(request.identifier, privacy: .public): \(error.localizedDescription, privacy: .public)")
                }
            }
        }
        result["notifications_restored"] = restored
        result["notifications_expired"] = expired
        result["notifications_failed"] = failed

        var resubmitted = 0, tasksFailed = 0
        if await BGTaskScheduler.shared.pendingTaskRequests().isEmpty {
            for task in tasks {
                do {
                    try await BackgroundOps.submit(task)
                    resubmitted += 1
                } catch {
                    tasksFailed += 1
                    Log.bridge.error("selftest.restore: \(task.identifier, privacy: .public): \(error.localizedDescription, privacy: .public)")
                }
            }
        }
        result["tasks_restored"] = resubmitted
        result["tasks_failed"] = tasksFailed
        return result
    }
}
