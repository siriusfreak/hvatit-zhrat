// Logging: os_log under the subsystem ru.siriusfrk.hvatit, so one predicate shows Swift and Rust together:
//   xcrun simctl spawn booted log stream --level debug --predicate 'subsystem == "ru.siriusfrk.hvatit"'

import Foundation
import os

enum Log {
    static let subsystem = "ru.siriusfrk.hvatit"
    static let app = Logger(subsystem: subsystem, category: "app")
    static let bridge = Logger(subsystem: subsystem, category: "bridge")
    static let rust = Logger(subsystem: subsystem, category: "rust")
}

/// `void hz_ios_log(int32_t level, const char *message)`: Rust's `log` crate (hz-mobile `logging.rs`).
/// Levels: 0 trace, 1 debug, 2 info, 3 warn, 4 error, 5 fault (a panic). Rust's info goes out as `notice` (the
/// default os_log level), so `log stream` and Console show it without `--level info`.
@_cdecl("hz_ios_log")
public func hzIosLog(_ level: Int32, _ message: UnsafePointer<CChar>?) {
    guard let message else { return }
    let text = String(cString: message)
    switch level {
    case ...1: Log.rust.debug("\(text, privacy: .public)")
    case 2: Log.rust.notice("\(text, privacy: .public)")
    case 3: Log.rust.warning("\(text, privacy: .public)")
    case 4: Log.rust.error("\(text, privacy: .public)")
    default: Log.rust.fault("\(text, privacy: .public)")
    }
}
