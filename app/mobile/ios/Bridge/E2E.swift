// e2e builds only (`../build-ios.sh --e2e` compiles with HZ_E2E; README.md "End-to-end"): the app's side of an
// automated run in the simulator. The host asks with Darwin notifications and reads the answers from the app
// container (`xcrun simctl get_app_container <udid> ru.siriusfrk.hvatit data`):
//
//   xcrun simctl spawn <udid> notifyutil -p ru.siriusfrk.hvatit.e2e.marks
//       → Library/Caches/hz-e2e/marks.json: where the screen's e2e marks are. The gpui view's frame goes to Rust
//         (hz-mobile src/ios/e2e.rs), which draws a frame and writes the file.
//   xcrun simctl spawn <udid> notifyutil -p ru.siriusfrk.hvatit.e2e.inspect
//       → Library/Caches/hz-e2e/inspect.json: what the app left in the system, read back from it: its meals and
//         water in Apple Health (HealthKit queries limited to this app's own source) and its pending and delivered
//         notifications. Both files carry a `seq` that grows with every answer.
#if HZ_E2E
import HealthKit
import UIKit
import UserNotifications

enum E2E {
    static let marks = "ru.siriusfrk.hvatit.e2e.marks"
    static let inspect = "ru.siriusfrk.hvatit.e2e.inspect"

    static var directory: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("hz-e2e", isDirectory: true)
    }

    /// AppDelegate, at every launch of an e2e build.
    static func install() {
        let center = CFNotificationCenterGetDarwinNotifyCenter()
        for name in [marks, inspect] {
            CFNotificationCenterAddObserver(center, nil, { _, _, name, _, _ in
                guard let name = name?.rawValue as String? else { return }
                DispatchQueue.main.async { MainActor.assumeIsolated { E2E.received(name) } }
            }, name as CFString, nil, .deliverImmediately)
        }
        Log.app.warning("e2e build: marks and inspection on request (Darwin notifications ru.siriusfrk.hvatit.e2e.*)")
    }

    @MainActor
    static func received(_ name: String) {
        switch name {
        case marks:
            guard let host = Chrome.shared.host as? HostViewController else {
                Log.app.notice("e2e: marks asked for before the window exists")
                return
            }
            let frame = host.gpuiFrameInWindow
            let scale = host.view.window?.screen.scale ?? host.traitCollection.displayScale
            hz_ios_e2e_marks(frame.minX, frame.minY, frame.width, frame.height, scale)
        case inspect:
            Task.detached { await Inspection.shared.run() }
        default:
            break
        }
    }

    static func write(_ name: String, _ object: JSONObject) {
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
            try data.write(to: directory.appendingPathComponent(name), options: .atomic)
        } catch {
            Log.app.error("e2e: \(name, privacy: .public) not written: \(error.localizedDescription, privacy: .public)")
        }
    }
}

/// One answer at a time, numbered.
actor Inspection {
    static let shared = Inspection()

    private var seq = 0

    func run() async {
        seq += 1
        var doc: JSONObject = ["seq": seq, "at_ms": Date().ms]
        doc["health"] = await health()
        doc["notifications"] = await notifications()
        E2E.write("inspect.json", doc)
    }

    /// The app's own HealthKit objects of the last 3 days: food correlations as `health.write_meals` saved them
    /// (sync id and version, the food name, the nutrients inside) and water samples; the sharing authorization of
    /// the types it writes.
    private func health() async -> JSONObject {
        guard HKHealthStore.isHealthDataAvailable() else { return ["available": false] }
        let store = HealthOps.store
        let since = Date().addingTimeInterval(-3 * 86_400)
        let own = NSCompoundPredicate(andPredicateWithSubpredicates: [
            HKQuery.predicateForSamples(withStart: since, end: nil, options: []),
            HKQuery.predicateForObjects(from: HKSource.default()),
        ])
        var out: JSONObject = ["available": true]
        var sharing: JSONObject = [:]
        for type in [HKQuantityType(.dietaryEnergyConsumed), HKQuantityType(.dietaryWater)] {
            sharing[type.identifier] = Self.name(store.authorizationStatus(for: type))
        }
        out["sharing"] = sharing
        do {
            let found = try await samples(of: HKCorrelationType(.food), predicate: own, in: store)
            out["meals"] = found.compactMap { $0 as? HKCorrelation }.map(Self.meal)
        } catch {
            out["meals_error"] = "\(error.localizedDescription)"
        }
        do {
            let found = try await samples(of: HKQuantityType(.dietaryWater), predicate: own, in: store)
            out["water"] = found.compactMap { $0 as? HKQuantitySample }.map { s -> JSONObject in
                [
                    "sync_id": s.metadata?[HKMetadataKeySyncIdentifier] as? String ?? "",
                    "version": (s.metadata?[HKMetadataKeySyncVersion] as? NSNumber)?.int64Value ?? 0,
                    "at_ms": s.startDate.ms,
                    "ml": s.quantity.doubleValue(for: .literUnit(with: .milli)),
                ]
            }
        } catch {
            out["water_error"] = "\(error.localizedDescription)"
        }
        return out
    }

    private static func meal(_ c: HKCorrelation) -> JSONObject {
        var nutrients: JSONObject = [:]
        for (type, suffix, unit, _) in HealthOps.nutrients {
            let total = c.objects(for: HKQuantityType(type)).compactMap { $0 as? HKQuantitySample }
                .reduce(0.0) { $0 + $1.quantity.doubleValue(for: unit) }
            if total > 0 || type == .dietaryEnergyConsumed { nutrients[suffix] = (total * 10).rounded() / 10 }
        }
        return [
            "sync_id": c.metadata?[HKMetadataKeySyncIdentifier] as? String ?? "",
            "version": (c.metadata?[HKMetadataKeySyncVersion] as? NSNumber)?.int64Value ?? 0,
            "name": c.metadata?[HKMetadataKeyFoodType] as? String ?? "",
            "meal_type": c.metadata?["HvatitMealType"] as? String ?? "",
            "at_ms": c.startDate.ms,
            "objects": c.objects.count,
            "nutrients": nutrients,
        ]
    }

    private static func name(_ status: HKAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: return "not_determined"
        case .sharingDenied: return "denied"
        case .sharingAuthorized: return "authorized"
        @unknown default: return "unknown"
        }
    }

    private func samples(of type: HKSampleType, predicate: NSPredicate, in store: HKHealthStore) async throws -> [HKSample] {
        try await withCheckedThrowingContinuation { continuation in
            let sort = NSSortDescriptor(key: HKSampleSortIdentifierStartDate, ascending: true)
            let query = HKSampleQuery(sampleType: type, predicate: predicate, limit: 500, sortDescriptors: [sort]) { _, results, error in
                if let error = error as? HKError, error.code == .errorNoData {
                    continuation.resume(returning: [])
                } else if let error {
                    continuation.resume(throwing: error)
                } else {
                    continuation.resume(returning: results ?? [])
                }
            }
            store.execute(query)
        }
    }

    /// The reminder plan as iOS holds it (`notify.schedule` replaces it as a whole) and what was shown already.
    private func notifications() async -> JSONObject {
        let center = NotifyOps.center
        let settings = await center.notificationSettings()
        let pending = await center.pendingNotificationRequests()
        let delivered = await center.deliveredNotifications()
        let requests: [JSONObject] = pending.map { request in
            var item: JSONObject = [
                "id": request.identifier,
                "title": request.content.title,
                "body": request.content.body,
                "category": request.content.categoryIdentifier,
            ]
            if let next = (request.trigger as? UNCalendarNotificationTrigger)?.nextTriggerDate() {
                item["next_ms"] = next.ms
            }
            return item
        }
        return [
            "authorization": NotifyOps.name(settings.authorizationStatus),
            "pending": requests.sorted { ($0["next_ms"] as? Int64 ?? 0) < ($1["next_ms"] as? Int64 ?? 0) },
            "delivered": delivered.map { ["id": $0.request.identifier, "title": $0.request.content.title] as JSONObject },
        ]
    }
}
#endif
