// bg.* and the BGTask launch handlers (ADR A11): ru.siriusfrk.hvatit.refresh (BGAppRefreshTask, ~30 s) and
// ru.siriusfrk.hvatit.scan (BGProcessingTask with network, minutes, usually overnight). A launch handler hands
// the task to Rust (`hz_ios_bg_run`), which answers `hz_ios_bg_done(token, ok)`.

import BackgroundTasks
import Foundation

enum BackgroundOps {
    static let refreshID = "ru.siriusfrk.hvatit.refresh"
    static let scanID = "ru.siriusfrk.hvatit.scan"
    /// Re-submitted by every launch handler before Rust runs, so a failed run does not end the chain; Rust's own
    /// bg.schedule at the end of a run replaces it.
    static let fallbackRefresh: TimeInterval = 3 * 3600

    static func register(_ table: inout [String: Bridge.Handler]) {
        table["bg.schedule"] = { args in try await schedule(args) }
        table["bg.cancel"] = { _ in cancel() }
    }

    /// AppDelegate, before didFinishLaunching returns (BGTaskScheduler requires it; registering an identifier
    /// twice terminates the app, so this runs once).
    static func registerLaunchHandlers() {
        let scheduler = BGTaskScheduler.shared
        let refresh = scheduler.register(forTaskWithIdentifier: refreshID, using: nil) { task in
            run(task, budget: 25)
        }
        let scan = scheduler.register(forTaskWithIdentifier: scanID, using: nil) { task in
            run(task, budget: 4 * 60)
        }
        if !refresh || !scan {
            Log.app.error("BGTaskScheduler refused a launch handler (refresh \(refresh), scan \(scan)): check BGTaskSchedulerPermittedIdentifiers")
        }
    }

    private static func run(_ task: BGTask, budget: TimeInterval) {
        Log.app.notice("background task \(task.identifier, privacy: .public) started")
        Task.detached { try? await submitRefresh(after: fallbackRefresh) }
        let identifier = task.identifier
        let token = BackgroundRuns.shared.add { ok in
            Log.app.notice("background task \(identifier, privacy: .public) done, ok \(ok)")
            task.setTaskCompleted(success: ok)
        }
        task.expirationHandler = {
            Log.app.notice("background task \(identifier, privacy: .public) expired")
            BackgroundRuns.shared.finish(token, ok: false)
        }
        let deadline = Int64((Date().timeIntervalSince1970 + budget) * 1000)
        task.identifier.withCString { hz_ios_bg_run($0, deadline, token) }
    }

    static func schedule(_ args: Args) async throws -> JSONObject {
        let after = max(60, Double(try args.int64("refresh_after_ms", default: 30 * 60 * 1000)) / 1000)
        try await submitRefresh(after: after)
        if args.bool("processing", default: false) {
            let request = BGProcessingTaskRequest(identifier: scanID)
            request.requiresNetworkConnectivity = true
            request.requiresExternalPower = false
            request.earliestBeginDate = Date(timeIntervalSinceNow: after)
            try await submit(request)
        } else {
            BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: scanID)
        }
        return [:]
    }

    static func cancel() -> JSONObject {
        BGTaskScheduler.shared.cancelAllTaskRequests()
        return [:]
    }

    private static func submitRefresh(after seconds: TimeInterval) async throws {
        let request = BGAppRefreshTaskRequest(identifier: refreshID)
        request.earliestBeginDate = Date(timeIntervalSinceNow: seconds)
        try await submit(request)
    }

    /// Also the selftest's restore (SelftestOps.swift).
    static func submit(_ request: BGTaskRequest) async throws {
        do {
            if #available(iOS 27.0, *) {
                try await BGTaskScheduler.shared.submitTaskRequest(request)
            } else {
                try BGTaskScheduler.shared.submit(request)
            }
        } catch {
            throw map(error)
        }
    }

    static func map(_ error: Error) -> Error {
        let ns = error as NSError
        guard ns.domain == BGTaskScheduler.errorDomain else { return error }
        switch BGTaskScheduler.Error.Code(rawValue: ns.code) {
        case .unavailable:
            // The Simulator, Background App Refresh switched off, or Low Power Mode.
            return BridgeError.unavailable(L10n.tr("Фоновое обновление недоступно (выключено в настройках или это симулятор)", "Background refresh is unavailable (off in Settings, or this is a simulator)"))
        case .tooManyPendingTaskRequests:
            return BridgeError.internal(L10n.tr("Слишком много фоновых задач в очереди", "Too many background tasks in the queue"))
        case .notPermitted:
            return BridgeError.internal(L10n.tr("Идентификатор фоновой задачи не разрешён в Info.plist", "The background task identifier isn't allowed in Info.plist"))
        default:
            return error
        }
    }
}

/// Work handed to Rust that iOS waits for (a BGTask, a notification action), by token. Each completion runs once:
/// on hz_ios_bg_done, on expiration or on a timeout, whichever is first.
final class BackgroundRuns: @unchecked Sendable {
    static let shared = BackgroundRuns()

    private let lock = NSLock()
    private var next: UInt64 = 1
    private var completions: [UInt64: (Bool) -> Void] = [:]

    func add(_ completion: @escaping (Bool) -> Void) -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        let token = next
        next += 1
        completions[token] = completion
        return token
    }

    func finish(_ token: UInt64, ok: Bool) {
        lock.lock()
        let completion = completions.removeValue(forKey: token)
        lock.unlock()
        completion?(ok)
    }

    /// Hands `start(token)` to Rust; `then(ok)` runs once, on hz_ios_bg_done or with false after `timeout`.
    func run(timeout: TimeInterval, _ start: (UInt64) -> Void, then completion: @escaping (Bool) -> Void) {
        let token = add(completion)
        DispatchQueue.global().asyncAfter(deadline: .now() + timeout) { self.finish(token, ok: false) }
        start(token)
    }
}

/// `void hz_ios_bg_done(uint64_t token, bool ok)`, from Rust on any thread.
@_cdecl("hz_ios_bg_done")
public func hzIosBgDone(_ token: UInt64, _ ok: Bool) {
    BackgroundRuns.shared.finish(token, ok: ok)
}
