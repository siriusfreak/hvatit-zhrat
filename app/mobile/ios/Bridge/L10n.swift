// The language of the texts the native side writes itself (docs/app/ADR-0003-i18n.md): its error messages, which
// Rust shows as they are, and the notification action. Rust tells it the person's choice with `app.set_language`
// (Settings «Язык / Language»); the choice is kept, so the next cold start speaks it before Rust runs. «System»
// (and a build Rust never told) follows the device: ru* → Russian, anything else → English, as the core does.

import Foundation

enum L10n {
    private static let key = "hz.language"

    /// "system", "ru" or "en".
    static var choice: String {
        UserDefaults.standard.string(forKey: key) ?? "system"
    }

    static var isRussian: Bool {
        switch choice {
        case "ru": return true
        case "en": return false
        default:
            guard let first = Locale.preferredLanguages.first?.lowercased(), !first.isEmpty else { return true }
            return first.hasPrefix("ru")
        }
    }

    /// One of two texts: `L10n.tr("Нет доступа к камере", "No access to the camera")`.
    static func tr(_ ru: String, _ en: String) -> String {
        isRussian ? ru : en
    }

    static func register(_ table: inout [String: Bridge.Handler]) {
        table["app.set_language"] = { args in try await set(args) }
    }

    /// `app.set_language {"choice", "locale"}`: kept for later; the notification action is renamed at once.
    @MainActor
    static func set(_ args: Args) throws -> JSONObject {
        let choice = args.optionalString("choice") ?? args.optionalString("locale") ?? "system"
        guard ["system", "ru", "en"].contains(choice) else {
            throw BridgeError.invalidArgs(tr("Неизвестный язык: \(choice)", "Unknown language: \(choice)"))
        }
        let before = isRussian
        UserDefaults.standard.set(choice, forKey: key)
        if isRussian != before { NotifyOps.registerCategories() }
        return [:]
    }
}
