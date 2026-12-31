// app.* — system services that are not a feature of their own.

import UIKit

enum AppOps {
    static func register(_ table: inout [String: Bridge.Handler]) {
        table["app.info"] = { _ in try info() }
        table["app.languages"] = { _ in languages() }
        table["app.open_settings"] = { _ in try await openSettings() }
        table["app.open_url"] = { args in try await openURL(args) }
        table["app.share_text"] = { args in try await shareText(args) }
        table["app.haptic"] = { args in try await haptic(args) }
        table["app.status_bar"] = { args in try await statusBar(args) }
        table["app.keyboard"] = { args in try await keyboard(args) }
        table["app.shake"] = { args in shake(args) }
        table["app.screenshot"] = { args in try await screenshot(args) }
    }

    static func info() throws -> JSONObject {
        let bundle = Bundle.main
        let paths = try AppPaths.current()
        return [
            "platform": "ios",
            "os_version": osVersion(),
            "app_version": bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "",
            "build": bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "",
            "device_model": deviceModel(),
            "flavor": "",
            "locale": localeIdentifier(),
            "timezone": TimeZone.current.identifier,
            "data_dir": paths.data.path,
            "cache_dir": paths.cache.path,
            "installation_id": try InstallationID.value(in: paths.data),
        ]
    }

    /// `app.languages`: the person's preferred languages in order ("en-US", "ru-RU"), as set in Settings → General
    /// → Language & Region (or the app's own language there). Locale.current follows the bundle's localizations
    /// instead, so it is not asked.
    static func languages() -> JSONObject {
        ["languages": Locale.preferredLanguages]
    }

    /// "27.2" or "27.2.1", like UIDevice.systemVersion (which is main-thread only).
    private static func osVersion() -> String {
        let v = ProcessInfo.processInfo.operatingSystemVersion
        return v.patchVersion > 0 ? "\(v.majorVersion).\(v.minorVersion).\(v.patchVersion)" : "\(v.majorVersion).\(v.minorVersion)"
    }

    /// "iPhone17,1"; the Simulator reports the model it simulates.
    private static func deviceModel() -> String {
        if let simulated = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] { return simulated }
        var info = utsname()
        uname(&info)
        return withUnsafeBytes(of: &info.machine) { raw in
            String(decoding: raw.prefix(while: { $0 != 0 }), as: UTF8.self)
        }
    }

    /// "ru_RU": language and region only (Locale.identifier may carry "@rg=…" and calendar keywords).
    private static func localeIdentifier() -> String {
        let locale = Locale.current
        let language = locale.language.languageCode?.identifier ?? "ru"
        guard let region = locale.region?.identifier else { return language }
        return "\(language)_\(region)"
    }

    @MainActor
    static func openSettings() async throws -> JSONObject {
        guard let url = URL(string: UIApplication.openSettingsURLString) else {
            throw BridgeError.unavailable(L10n.tr("Настройки недоступны", "Settings are unavailable"))
        }
        _ = await UIApplication.shared.open(url)
        return [:]
    }

    @MainActor
    static func openURL(_ args: Args) async throws -> JSONObject {
        let text = try args.string("url")
        guard let url = URL(string: text), url.scheme != nil else {
            throw BridgeError.invalidArgs(L10n.tr("Неверная ссылка: \(text)", "Invalid link: \(text)"))
        }
        let opened = await UIApplication.shared.open(url)
        return ["opened": opened]
    }

    @MainActor
    static func shareText(_ args: Args) async throws -> JSONObject {
        let text = try args.string("text")
        let sheet = UIActivityViewController(activityItems: [text], applicationActivities: nil)
        let completed: Bool = try await withCheckedThrowingContinuation { continuation in
            sheet.completionWithItemsHandler = { _, completed, _, error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume(returning: completed) }
            }
            do {
                try Presenter.present(sheet)
            } catch {
                sheet.completionWithItemsHandler = nil
                continuation.resume(throwing: error)
            }
        }
        return ["completed": completed]
    }

    @MainActor
    static func haptic(_ args: Args) async throws -> JSONObject {
        switch try args.string("kind") {
        case "light": UIImpactFeedbackGenerator(style: .light).impactOccurred()
        case "medium": UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        case "success": UINotificationFeedbackGenerator().notificationOccurred(.success)
        case "warning": UINotificationFeedbackGenerator().notificationOccurred(.warning)
        case "error": UINotificationFeedbackGenerator().notificationOccurred(.error)
        case "selection": UISelectionFeedbackGenerator().selectionChanged()
        case let other: throw BridgeError.invalidArgs(L10n.tr("Неизвестный вид отклика: \(other)", "Unknown haptic kind: \(other)"))
        }
        return [:]
    }

    @MainActor
    static func statusBar(_ args: Args) async throws -> JSONObject {
        Chrome.shared.set(lightGlyphs: args.bool("light", default: false))
        return [:]
    }

    /// gpui's hidden text view lives in Rust (gpui-mobile); this only hops to the main thread for it.
    @MainActor
    static func keyboard(_ args: Args) async throws -> JSONObject {
        let show = args.bool("show", default: true)
        let kind = args.optionalString("kind") ?? "default"
        guard ["default", "number", "decimal", "email"].contains(kind) else {
            throw BridgeError.invalidArgs(L10n.tr("Неизвестный вид клавиатуры: \(kind)", "Unknown keyboard kind: \(kind)"))
        }
        kind.withCString { hz_ios_keyboard(show, $0) }
        return [:]
    }
}

extension AppOps {
    /// `app.shake` (ADR-0006 §5.1): the system's shake gesture reaches `HZWindow`, which posts `shake` while this
    /// is on. Every iPhone has it; the person may have turned it off in Accessibility → Touch → Shake to Undo,
    /// which the app cannot read, and Settings says so.
    static func shake(_ args: Args) -> JSONObject {
        Shake.enabled = args.bool("enabled", default: false)
        return ["supported": true]
    }

    /// `app.screenshot` (ADR-0006 §4.2): the key window drawn into a JPEG in Caches/screenshots, its long side at
    /// most `max_edge`. The Metal layer of gpui is drawn only when it keeps its contents; an empty (one-colour)
    /// frame is `unavailable`, and the app goes without a screenshot.
    @MainActor
    static func screenshot(_ args: Args) async throws -> JSONObject {
        guard let window = Presenter.keyWindow else {
            throw BridgeError.unavailable(L10n.tr("Нет окна для снимка", "No window to capture"))
        }
        let maxEdge = CGFloat(try args.int("max_edge", default: 2048))
        let quality = CGFloat(try args.double("quality", default: 0.8))
        let size = window.bounds.size
        guard size.width > 0, size.height > 0 else {
            throw BridgeError.unavailable(L10n.tr("Окно пустое", "The window is empty"))
        }
        let format = UIGraphicsImageRendererFormat()
        format.scale = min(window.screen.scale, maxEdge / max(size.width, size.height))
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            _ = window.drawHierarchy(in: window.bounds, afterScreenUpdates: false)
        }
        guard let cg = image.cgImage, !Self.blank(cg), let data = image.jpegData(compressionQuality: quality) else {
            throw BridgeError.unavailable(L10n.tr("Снимок экрана не получился", "The screenshot came out empty"))
        }
        let file = try AppPaths.cache("screenshots").appendingPathComponent("\(UUID().uuidString).jpg")
        try data.write(to: file, options: .atomic)
        return ["path": file.path, "width": cg.width, "height": cg.height]
    }

    /// One colour everywhere, sampled on a grid: the frame was not drawn.
    private static func blank(_ image: CGImage) -> Bool {
        let (w, h) = (16, 32)
        var pixels = [UInt8](repeating: 0, count: w * h * 4)
        guard let ctx = CGContext(data: &pixels, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                                  space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        let first = Array(pixels[0..<4])
        return stride(from: 0, to: pixels.count, by: 4).allSatisfy { Array(pixels[$0..<$0 + 4]) == first }
    }
}

/// Whether a shake is reported (`app.shake`); read on the main thread by `HZWindow`.
enum Shake {
    private static let lock = NSLock()
    private static var on = false

    static var enabled: Bool {
        get { lock.lock(); defer { lock.unlock() }; return on }
        set { lock.lock(); on = newValue; lock.unlock() }
    }
}

/// The container directories Rust also derives from $HOME (hz-mobile `ios.rs`): keep the two in step.
struct AppPaths {
    let data: URL
    let cache: URL

    static func current() throws -> AppPaths {
        let fm = FileManager.default
        do {
            let data = try fm.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
            let cache = try fm.url(for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
            return AppPaths(data: data, cache: cache)
        } catch {
            throw BridgeError.internal(L10n.tr("Нет каталога данных приложения: \(error.localizedDescription)", "No app data folder: \(error.localizedDescription)"))
        }
    }

    /// A subdirectory of Caches for the bridge's own files (exports, picks, recordings).
    static func cache(_ name: String) throws -> URL {
        let dir = try current().cache.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }
}

/// A random id per installation, in the data directory: a reinstall is a new device for the server, and it is
/// readable in background launches before the keychain would be.
enum InstallationID {
    private static let lock = NSLock()

    static func value(in dir: URL) throws -> String {
        lock.lock()
        defer { lock.unlock() }
        let file = dir.appendingPathComponent("installation-id")
        if let text = try? String(contentsOf: file, encoding: .utf8) {
            let id = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if UUID(uuidString: id) != nil { return id }
        }
        let id = UUID().uuidString.lowercased()
        do {
            try Data(id.utf8).write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        } catch {
            throw BridgeError.internal(L10n.tr("Не удалось сохранить идентификатор установки: \(error.localizedDescription)", "Couldn't save the installation id: \(error.localizedDescription)"))
        }
        return id
    }
}
