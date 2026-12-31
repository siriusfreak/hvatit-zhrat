// Not a test of the app's own UI (gpui draws it, XCUITest cannot see into it): this answers the system dialogs
// that the bridge selftest (`-hz-selftest-full`) and `xcrun simctl openurl` raise in the simulator, where nobody
// is there to tap. The selftest itself reports through HZSELFTEST lines in os_log (README.md, "Selftest").
//
//   TEST_RUNNER_HZ_LAUNCH=selftest-full TEST_RUNNER_HZ_TAP_SECONDS=200 \
//   xcodebuild test-without-building -project Hvatit.xcodeproj -scheme Hvatit -destination id=<udid> \
//     -only-testing:HvatitUITests/SystemDialogsUITests/testTapSystemDialogs
//
// HZ_LAUNCH=selftest-full launches the app with the full selftest; without it the test only taps for
// HZ_TAP_SECONDS while something else (simctl openurl) raises dialogs. TEST_RUNNER_HZ_SIM_PHOTO_KINDS=1 is passed on.

import XCTest

final class SystemDialogsUITests: XCTestCase {
    /// Where dialogs come from, and the labels to tap there in the order they win when a dialog shows several:
    /// a link prompt has Cancel and Open; the iOS 27 Health sheet has "Select All 15 Topics" at the top and
    /// "Continue" three pages down (its tree also carries a stale, invisible "Allow"), then a page that asks how
    /// much history to share ("All Recorded Data and Future Data", then Allow); the share sheet is closed by its
    /// Copy action; the login sheet (SafariViewService) by its close button. A trailing `*` matches a prefix, a leading `~` a substring.
    /// The iOS 27.3 simulator hosts the Health sheet in its own view service (HealthPrivacyService), whose elements
    /// the app's tree does not show; earlier runtimes showed them in the app's.
    static let sources: [(bundle: String, labels: [String])] = [
        ("com.apple.springboard", [
            "Open", "Открыть",
            "Allow", "Разрешить",
            "Allow Full Access", "Разрешить полный доступ",
            "Cancel", "Отменить", "Отмена",
            // The selftest's banner (notify.show): tapping it is the `notification` event's path.
            "~Самопроверка: так выглядит",
        ]),
        ("ru.siriusfrk.hvatit", [
            "Select All*", "Выбрать все*", "Turn On All", "Включить все",
            "Continue", "Продолжить",
            "All Recorded Data*", "Все записанные данные*",
            "Allow", "Разрешить",
            "Copy", "Скопировать",
            "Close", "Закрыть",
            "Cancel", "Отменить", "Отмена",
        ]),
        ("com.apple.SafariViewService", [
            "Close", "Закрыть", "Cancel", "Отмена", "Done", "Готово",
        ]),
        ("com.apple.HealthPrivacyService", [
            "Select All*", "Выбрать все*", "Turn On All", "Включить все",
            "Continue", "Продолжить",
            "All Recorded Data*", "Все записанные данные*",
            "Allow", "Разрешить",
        ]),
    ]

    /// Tapped once per dialog: tapping "Select All" again would undo it, and both would win over Allow forever.
    /// After the selection the Health sheet is scrolled to its end, where Continue is.
    static let oneShot: Set<String> = [
        "Select All*", "Выбрать все*", "Turn On All", "Включить все", "All Recorded Data*", "Все записанные данные*",
    ]
    static let scrollAfter: Set<String> = ["Select All*", "Выбрать все*", "Turn On All", "Включить все"]

    func testTapSystemDialogs() {
        let env = ProcessInfo.processInfo.environment
        let seconds = Double(env["HZ_TAP_SECONDS"] ?? "") ?? 90
        let app = XCUIApplication(bundleIdentifier: "ru.siriusfrk.hvatit")
        if env["HZ_LAUNCH"] == "selftest-full" {
            app.launchArguments = ["-hz-selftest-full"]
            // Passed through to the app: the simulator's photo-kind hook (Bridge/PhotoClassifier.swift), the log level.
            for key in ["HZ_SIM_PHOTO_KINDS", "HZ_LOG", "HZ_SELFTEST_ONLY"] {
                if let value = env[key] { app.launchEnvironment[key] = value }
            }
            app.launch()
        }
        let deadline = Date().addingTimeInterval(seconds)
        var taps: [String] = []
        var suppressed: [String: Int] = [:]
        var swipes = 0
        while Date() < deadline {
            if swipes > 0 {
                // After "Select All" the Health sheet's Allow is three pages down, in a lazily laid out list whose
                // off-screen rows report a placeholder frame: scroll to the end before looking for it.
                swipes -= 1
                app.swipeUp()
                Thread.sleep(forTimeInterval: 0.5)
                continue
            }
            if env["HZ_TRACE"] == "1" { trace(env["HZ_TRACE_TEXT"] ?? "Хватит жрать") }
            var tapped: String?
            for source in Self.sources {
                let application = source.bundle == "ru.siriusfrk.hvatit" ? app : XCUIApplication(bundleIdentifier: source.bundle)
                // SpringBoard always; the app and SafariViewService (the login sheet) only while XCUITest reports them
                // in front. In the background their trees keep stale elements, and SafariViewService reports frames
                // relative to its sheet, so blind taps there miss (README.md, "Selftest").
                guard source.bundle == "com.apple.springboard" || application.state == .runningForeground else { continue }
                var labels = source.labels.filter { (suppressed[$0] ?? 0) == 0 }
                // HZ_TAP_TEXT: one more substring to tap on SpringBoard (a banner of `xcrun simctl push`).
                if source.bundle == "com.apple.springboard", let extra = env["HZ_TAP_TEXT"], !extra.isEmpty {
                    labels.append("~" + extra)
                }
                if let label = Self.tapFirst(in: application, labels: labels) {
                    tapped = "\(source.bundle): \(label)"
                    if Self.oneShot.contains(label) { suppressed[label] = 6 }
                    if Self.scrollAfter.contains(label) { swipes = 4 }
                    break
                }
            }
            for key in suppressed.keys { suppressed[key] = max(0, (suppressed[key] ?? 0) - 1) }
            guard let tapped else {
                Thread.sleep(forTimeInterval: 0.5)
                continue
            }
            taps.append(tapped)
            print("HZTAP \(tapped)")
            Thread.sleep(forTimeInterval: 1.0)
        }
        print("HZTAP done: \(taps.count) tap(s): \(taps.joined(separator: ", "))")
    }

    /// «Записать все» on a `drafts` notification as a person does it: a long press on the banner, then the action.
    /// HZ_ACTION_SCENE=background sends the app home first (the headless path of NotifyOps' delegate), anything
    /// else keeps it open (the `notification` event). The banner is a `xcrun simctl push` whose text contains
    /// HZ_TAP_TEXT, sent by the host once this prints `HZTAP ready` (README.md, "Selftest").
    func testNotificationAction() throws {
        let env = ProcessInfo.processInfo.environment
        let marker = try XCTUnwrap(env["HZ_TAP_TEXT"], "HZ_TAP_TEXT: a text of the pushed banner")
        // The action speaks the app's language (L10n: the choice in Settings, else the device's).
        let labels = env["HZ_ACTION_LABEL"].map { [$0] } ?? ["Записать все", "Log all"]
        let app = XCUIApplication(bundleIdentifier: "ru.siriusfrk.hvatit")
        app.launch()
        Thread.sleep(forTimeInterval: 2)
        let background = env["HZ_ACTION_SCENE"] == "background"
        if background {
            XCUIDevice.shared.press(.home)
            XCTAssertTrue(app.wait(for: .runningBackgroundSuspended, timeout: 15) || app.state == .runningBackground)
        }
        print("HZTAP ready (\(background ? "background" : "foreground"))")
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let banner = springboard.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", marker)).firstMatch
        let wait = Double(env["HZ_TAP_SECONDS"] ?? "") ?? 90
        XCTAssertTrue(banner.waitForExistence(timeout: wait), "no banner with \(marker)")
        banner.press(forDuration: 1.5)
        let button = springboard.buttons
            .matching(NSPredicate(format: "label IN %@", labels)).firstMatch
        XCTAssertTrue(button.waitForExistence(timeout: 10), "no action «\(labels.joined(separator: "» / «"))» after the long press")
        let action = button.label
        button.tap()
        print("HZTAP \(action) (\(background ? "background" : "foreground"))")
        // The headless confirm (or the event) runs meanwhile; the app's log tells which.
        Thread.sleep(forTimeInterval: 10)
    }

    /// HZ_TRACE=1: every element of SpringBoard and the app whose label contains `text`, with type and frame.
    private func trace(_ text: String) {
        for bundle in ["com.apple.springboard", "ru.siriusfrk.hvatit", "com.apple.SafariViewService"] {
            guard let root = try? XCUIApplication(bundleIdentifier: bundle).snapshot() else { continue }
            var stack: [XCUIElementSnapshot] = [root]
            while let node = stack.popLast() {
                if node.label.contains(text) {
                    print("HZTRACE \(bundle) type=\(node.elementType.rawValue) '\(node.label)' \(node.frame)")
                }
                stack.append(contentsOf: node.children)
            }
        }
    }

    /// Prints the accessibility tree of the app (and SpringBoard) as it is now: for finding the labels of a
    /// dialog that a new iOS version redesigned. HZ_DUMP_AFTER waits that many seconds first.
    func testDumpAccessibilityTree() throws {
        let env = ProcessInfo.processInfo.environment
        Thread.sleep(forTimeInterval: Double(env["HZ_DUMP_AFTER"] ?? "") ?? 0)
        for bundle in ["ru.siriusfrk.hvatit", "com.apple.springboard"] {
            let root = try XCUIApplication(bundleIdentifier: bundle).snapshot()
            var lines: [String] = []
            func walk(_ node: XCUIElementSnapshot, _ depth: Int) {
                if !node.label.isEmpty || node.elementType == .button || node.elementType == .switch {
                    let f = node.frame
                    lines.append("\(String(repeating: "  ", count: min(depth, 12)))\(node.elementType.rawValue) '\(node.label)' "
                        + "value=\(node.value.map { "\($0)" } ?? "-") enabled=\(node.isEnabled) "
                        + "[\(Int(f.minX)),\(Int(f.minY)) \(Int(f.width))x\(Int(f.height))]")
                }
                for child in node.children { walk(child, depth + 1) }
            }
            walk(root, 0)
            print("HZDUMP \(bundle): \(lines.count) elements\n" + lines.joined(separator: "\n"))
        }
    }

    /// Whether `application` shows an element that `tapFirst` would tap (the e2e driver's screenshot before it).
    static func findFirst(in application: XCUIApplication, labels: [String]) -> Bool {
        guard !labels.isEmpty, let root = try? application.snapshot() else { return false }
        var stack: [XCUIElementSnapshot] = [root]
        while let node = stack.popLast() {
            let tappable = node.elementType == .button || node.elementType == .cell || node.elementType == .staticText
                || node.elementType == .other
            if tappable, node.isEnabled, node.frame.width > 0, node.frame.height > 0,
               labels.contains(where: { matches($0, node.label) }) {
                return true
            }
            stack.append(contentsOf: node.children)
        }
        return false
    }

    static func matches(_ pattern: String, _ label: String) -> Bool {
        if pattern.hasPrefix("~") { return label.contains(pattern.dropFirst()) }
        return pattern.hasSuffix("*") ? label.hasPrefix(String(pattern.dropLast())) : label == pattern
    }

    /// Taps the first enabled element whose label matches one of `labels` (buttons, cells, texts). One snapshot
    /// of the whole tree finds it (querying label by label takes seconds on SpringBoard); the tap goes through the
    /// element itself, which remote views (the Health sheet) accept, with a coordinate tap as the fallback.
    /// Also the e2e driver's (E2EDriverUITests).
    static func tapFirst(in application: XCUIApplication, labels: [String]) -> String? {
        guard !labels.isEmpty, let root = try? application.snapshot() else { return nil }
        var found: [String: (label: String, frame: CGRect)] = [:]
        var stack: [XCUIElementSnapshot] = [root]
        while let node = stack.popLast() {
            let tappable = node.elementType == .button || node.elementType == .cell || node.elementType == .staticText
                || node.elementType == .other
            if tappable, node.isEnabled, node.frame.width > 0, node.frame.height > 0,
               let pattern = labels.first(where: { matches($0, node.label) }), found[pattern] == nil {
                found[pattern] = (node.label, node.frame)
            }
            stack.append(contentsOf: node.children)
        }
        guard let pattern = labels.first(where: { found[$0] != nil }), let hit = found[pattern] else { return nil }
        let screen = application.frame
        if screen.height > 0, hit.frame.minY >= screen.maxY - 20 || hit.frame.maxY <= screen.minY {
            // Off screen (the Health sheet's Allow sits after its list of types; remote views report such elements
            // as hittable anyway): scroll and look again.
            application.swipeUp()
            return "\(pattern) (scrolled)"
        }
        let element = application.descendants(matching: .any)
            .matching(NSPredicate(format: "label == %@", hit.label)).firstMatch
        if element.exists, element.isHittable {
            element.tap()
            return pattern
        }
        application.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
            .withOffset(CGVector(dx: hit.frame.midX, dy: hit.frame.midY))
            .tap()
        return pattern
    }
}
