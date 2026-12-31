// The native side of app/mobile/BRIDGE.md: one asynchronous call `op + JSON`, answered exactly once.
//
// Rust calls `hz_native_call(op, args, token)` from any thread. The dispatcher copies the strings, parses the
// arguments and runs the operation as a Swift task, so the caller (often the gpui main thread) never waits. Every
// path ends in `Reply`, which sends `hz_native_result(token, json)` once: a result object, or
// `{"error": {"code", "message"}}` with one of the codes below.

import Foundation

typealias JSONObject = [String: Any]

/// Error codes of BRIDGE.md.
enum BridgeCode: String {
    case unavailable
    case denied
    case cancelled
    case notFound = "not_found"
    case invalidArgs = "invalid_args"
    case `internal`
}

struct BridgeError: Error, CustomStringConvertible {
    let code: BridgeCode
    let message: String

    static func unavailable(_ message: String) -> BridgeError { .init(code: .unavailable, message: message) }
    static func denied(_ message: String) -> BridgeError { .init(code: .denied, message: message) }
    static func cancelled(_ message: String = L10n.tr("Отменено", "Cancelled")) -> BridgeError { .init(code: .cancelled, message: message) }
    static func notFound(_ message: String) -> BridgeError { .init(code: .notFound, message: message) }
    static func invalidArgs(_ message: String) -> BridgeError { .init(code: .invalidArgs, message: message) }
    static func `internal`(_ message: String) -> BridgeError { .init(code: .internal, message: message) }

    /// Any error as a bridge error. Each bridge maps its framework's errors first (HealthKit, Photos, …);
    /// whatever is left is `internal` with the system's own description.
    static func from(_ error: Error) -> BridgeError {
        if let error = error as? BridgeError { return error }
        if error is CancellationError { return .cancelled() }
        let ns = error as NSError
        return .internal("\(ns.localizedDescription) (\(ns.domain) \(ns.code))")
    }

    var description: String { "\(code.rawValue): \(message)" }
}

/// The arguments of one call, with typed accessors that fail as `invalid_args`.
struct Args {
    let raw: JSONObject

    init(_ raw: JSONObject) { self.raw = raw }

    func string(_ key: String) throws -> String {
        guard let value = raw[key] as? String else { throw BridgeError.invalidArgs(L10n.tr("`\(key)`: ожидалась строка", "`\(key)`: expected a string")) }
        return value
    }

    func optionalString(_ key: String) -> String? {
        raw[key] as? String
    }

    func int64(_ key: String, default fallback: Int64? = nil) throws -> Int64 {
        if let number = raw[key] as? NSNumber, !isBool(number) {
            let double = number.doubleValue
            guard double.isFinite, abs(double) < 9.2e18 else { throw BridgeError.invalidArgs(L10n.tr("`\(key)`: число вне диапазона", "`\(key)`: number out of range")) }
            return number.int64Value
        }
        if raw[key] == nil || raw[key] is NSNull, let fallback { return fallback }
        throw BridgeError.invalidArgs(L10n.tr("`\(key)`: ожидалось целое число", "`\(key)`: expected an integer"))
    }

    func int(_ key: String, default fallback: Int? = nil) throws -> Int {
        Int(try int64(key, default: fallback.map(Int64.init)))
    }

    func double(_ key: String, default fallback: Double? = nil) throws -> Double {
        if let number = raw[key] as? NSNumber, !isBool(number), number.doubleValue.isFinite { return number.doubleValue }
        if raw[key] == nil || raw[key] is NSNull, let fallback { return fallback }
        throw BridgeError.invalidArgs(L10n.tr("`\(key)`: ожидалось число", "`\(key)`: expected a number"))
    }

    func bool(_ key: String, default fallback: Bool) -> Bool {
        (raw[key] as? Bool) ?? fallback
    }

    func strings(_ key: String) throws -> [String] {
        guard let list = raw[key] as? [Any] else { throw BridgeError.invalidArgs(L10n.tr("`\(key)`: ожидался список строк", "`\(key)`: expected a list of strings")) }
        return try list.map {
            guard let s = $0 as? String else { throw BridgeError.invalidArgs(L10n.tr("`\(key)`: ожидался список строк", "`\(key)`: expected a list of strings")) }
            return s
        }
    }

    func objects(_ key: String) throws -> [Args] {
        guard let list = raw[key] as? [Any] else { throw BridgeError.invalidArgs(L10n.tr("`\(key)`: ожидался список объектов", "`\(key)`: expected a list of objects")) }
        return try list.map {
            guard let o = $0 as? JSONObject else { throw BridgeError.invalidArgs(L10n.tr("`\(key)`: ожидался список объектов", "`\(key)`: expected a list of objects")) }
            return Args(o)
        }
    }

    func object(_ key: String) throws -> Args {
        guard let o = raw[key] as? JSONObject else { throw BridgeError.invalidArgs(L10n.tr("`\(key)`: ожидался объект", "`\(key)`: expected an object")) }
        return Args(o)
    }

    /// JSON `true`/`false` arrive as NSNumber too; they are never numbers here.
    private func isBool(_ n: NSNumber) -> Bool {
        CFGetTypeID(n) == CFBooleanGetTypeID()
    }
}

/// Sends the one result of a call. Thread-safe; a second answer is dropped (and logged), a reply that is never
/// answered sends `internal` when it is released, so Rust never waits forever.
final class Reply {
    let op: String
    private let token: UInt64
    private let lock = NSLock()
    private var answered = false

    init(op: String, token: UInt64) {
        self.op = op
        self.token = token
    }

    func success(_ result: JSONObject) {
        send(result)
    }

    func failure(_ error: Error) {
        let e = BridgeError.from(error)
        if e.code == .internal { Log.bridge.error("\(self.op, privacy: .public): \(e.message, privacy: .public)") }
        send(["error": ["code": e.code.rawValue, "message": e.message]])
    }

    private func send(_ object: JSONObject) {
        lock.lock()
        let first = !answered
        answered = true
        lock.unlock()
        guard first else {
            Log.bridge.error("\(self.op, privacy: .public): a second result was dropped")
            return
        }
        var payload = object
        if !JSONSerialization.isValidJSONObject(payload) {
            Log.bridge.error("\(self.op, privacy: .public): the result is not valid JSON")
            payload = ["error": ["code": BridgeCode.internal.rawValue, "message": L10n.tr("\(op): результат не сериализуется в JSON", "\(op): the result can't be serialized to JSON")]]
        }
        let data = (try? JSONSerialization.data(withJSONObject: payload)) ?? Data(#"{"error":{"code":"internal","message":"json"}}"#.utf8)
        var bytes = [UInt8](data)
        bytes.append(0)
        bytes.withUnsafeBufferPointer { buffer in
            buffer.baseAddress!.withMemoryRebound(to: CChar.self, capacity: buffer.count) { hz_native_result(token, $0) }
        }
    }

    deinit {
        lock.lock()
        let pending = !answered
        lock.unlock()
        if pending { failure(BridgeError.internal(L10n.tr("\(op): операция завершилась без результата", "\(op): the operation ended without a result"))) }
    }
}

/// The op table. Built once, read-only afterwards, so lookups need no lock.
final class Bridge {
    typealias Handler = (Args) async throws -> JSONObject

    static let shared = Bridge()

    private let handlers: [String: Handler]

    private init() {
        var table: [String: Handler] = [:]
        AppOps.register(&table)
        L10n.register(&table)
        AuthOps.register(&table)
        SecureOps.register(&table)
        PhotoOps.register(&table)
        PickerOps.register(&table)
        HealthOps.register(&table)
        NotifyOps.register(&table)
        BackgroundOps.register(&table)
        AudioOps.register(&table)
        // Private to the selftest; only in launches with -hz-selftest[-full] / HZ_SELFTEST.
        SelftestOps.register(&table)
        handlers = table
    }

    var ops: [String] { handlers.keys.sorted() }

    func dispatch(op: String, args: Data, token: UInt64) {
        let reply = Reply(op: op, token: token)
        guard let handler = handlers[op] else {
            reply.failure(BridgeError.unavailable(L10n.tr("Операция \(op) не поддерживается на iOS", "Operation \(op) isn't supported on iOS")))
            return
        }
        let parsed: JSONObject
        do {
            guard let object = try JSONSerialization.jsonObject(with: args.isEmpty ? Data("{}".utf8) : args) as? JSONObject else {
                reply.failure(BridgeError.invalidArgs(L10n.tr("\(op): аргументы должны быть объектом JSON", "\(op): the arguments must be a JSON object")))
                return
            }
            parsed = object
        } catch {
            reply.failure(BridgeError.invalidArgs(L10n.tr("\(op): аргументы не JSON (\(error.localizedDescription))", "\(op): the arguments aren't JSON (\(error.localizedDescription))")))
            return
        }
        Task.detached(priority: .userInitiated) {
            do {
                reply.success(try await handler(Args(parsed)))
            } catch {
                reply.failure(error)
            }
        }
    }
}

/// `void hz_native_call(const char *op, const char *args, uint64_t token)` — see BRIDGE.md "Transport".
@_cdecl("hz_native_call")
public func hzNativeCall(_ op: UnsafePointer<CChar>?, _ args: UnsafePointer<CChar>?, _ token: UInt64) {
    // Both strings are valid only during this call: copy before anything else.
    let name = op.map { String(cString: $0) } ?? ""
    let data = args.map { Data(bytes: $0, count: strlen($0)) } ?? Data()
    Bridge.shared.dispatch(op: name, args: data, token: token)
}

/// Unsolicited events to Rust (BRIDGE.md "Events").
enum Events {
    static func post(_ type: String, _ fields: JSONObject = [:]) {
        var object = fields
        object["type"] = type
        guard JSONSerialization.isValidJSONObject(object),
              let data = try? JSONSerialization.data(withJSONObject: object) else {
            Log.bridge.error("event \(type, privacy: .public) is not valid JSON")
            return
        }
        var bytes = [UInt8](data)
        bytes.append(0)
        bytes.withUnsafeBufferPointer { buffer in
            buffer.baseAddress!.withMemoryRebound(to: CChar.self, capacity: buffer.count) { hz_native_event($0) }
        }
    }

    static func lifecycle(_ state: String) {
        post("lifecycle", ["state": state])
    }
}

/// Blocking work (PhotoKit synchronous requests, Vision, ImageIO) runs here, never on the main thread or the
/// Swift concurrency pool.
enum Work {
    private static let queue = DispatchQueue(label: "ru.siriusfrk.hvatit.bridge.work", qos: .userInitiated, attributes: .concurrent)

    static func run<T>(_ body: @escaping () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                do { continuation.resume(returning: try body()) } catch { continuation.resume(throwing: error) }
            }
        }
    }
}

/// Whether a scene is in the foreground; set by the SceneDelegate, readable from any thread. A background
/// launch (a BGTask) starts with false.
enum AppState {
    private static let lock = NSLock()
    private static var foreground = false

    static var isForeground: Bool {
        get { lock.lock(); defer { lock.unlock() }; return foreground }
        set { lock.lock(); foreground = newValue; lock.unlock() }
    }
}

extension Date {
    init(ms: Int64) {
        self.init(timeIntervalSince1970: Double(ms) / 1000)
    }

    var ms: Int64 {
        Int64((timeIntervalSince1970 * 1000).rounded())
    }
}
