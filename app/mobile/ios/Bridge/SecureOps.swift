// secure.* — tokens in the keychain: generic passwords of service ru.siriusfrk.hvatit, readable after the first
// unlock (background tasks refresh tokens while the phone is locked), never synced or migrated to another device.

import Foundation
import Security

enum SecureOps {
    static let service = "ru.siriusfrk.hvatit"

    static func register(_ table: inout [String: Bridge.Handler]) {
        table["secure.get"] = { args in try get(try key(args)) }
        table["secure.set"] = { args in try set(try key(args), try args.string("value")) }
        table["secure.delete"] = { args in try delete(try key(args)) }
    }

    private static func key(_ args: Args) throws -> String {
        let key = try args.string("key")
        guard !key.isEmpty, key.count <= 128 else { throw BridgeError.invalidArgs("Неверный ключ: «\(key)»") }
        return key
    }

    private static func base(_ key: String) -> [CFString: Any] {
        [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrAccount: key,
        ]
    }

    static func get(_ key: String) throws -> JSONObject {
        var query = base(key)
        query[kSecReturnData] = true
        query[kSecMatchLimit] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        switch status {
        case errSecSuccess:
            guard let data = item as? Data, let value = String(data: data, encoding: .utf8) else {
                throw BridgeError.internal("Запись связки ключей «\(key)» повреждена")
            }
            return ["value": value]
        case errSecItemNotFound:
            return ["value": NSNull()]
        default:
            throw failure(status, key)
        }
    }

    static func set(_ key: String, _ value: String) throws -> JSONObject {
        let data = Data(value.utf8)
        let update: [CFString: Any] = [
            kSecValueData: data,
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var status = SecItemUpdate(base(key) as CFDictionary, update as CFDictionary)
        if status == errSecItemNotFound {
            var add = base(key)
            add[kSecValueData] = data
            add[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            status = SecItemAdd(add as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw failure(status, key) }
        return [:]
    }

    static func delete(_ key: String) throws -> JSONObject {
        let status = SecItemDelete(base(key) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw failure(status, key) }
        return [:]
    }

    private static func failure(_ status: OSStatus, _ key: String) -> BridgeError {
        let text = (SecCopyErrorMessageString(status, nil) as String?) ?? "OSStatus \(status)"
        switch status {
        case errSecInteractionNotAllowed:
            // Before the first unlock after a reboot the item is not readable yet.
            return .unavailable("Связка ключей недоступна до первой разблокировки телефона")
        case errSecMissingEntitlement:
            return .unavailable("Нет доступа к связке ключей (подпись приложения): \(text)")
        default:
            return .internal("Связка ключей, «\(key)»: \(text) (\(status))")
        }
    }
}
