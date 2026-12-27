// The hands of an end-to-end run in the simulator (README.md, "End-to-end"). gpui draws the app, so XCUITest finds
// no buttons in it: the host (`e2e/drive.py`) reads where they are from the app's marks file (e2e builds,
// Bridge/E2E.swift) and sends this test commands through files in HZ_DRIVE_DIR — touch a point, type, look for the
// keyboard, answer system dialogs. The test never launches the app: the host does (`xcrun simctl launch`, with the
// test account in the environment), after this test said it is ready.
//
//   TEST_RUNNER_HZ_DRIVE_DIR=<dir> xcodebuild test-without-building -project Hvatit.xcodeproj -scheme Hvatit \
//     -destination id=<udid> -derivedDataPath build/DerivedData -only-testing:HvatitUITests/E2EDriverUITests/testDrive
//
// Protocol: the host writes `<dir>/cmd-<n>.json` (n = 1, 2, …, through a temporary name and a rename); the test runs
// it and writes `<dir>/res-<n>.json` ({"ok": bool, "error": …, …}). `<dir>/ready` appears once it listens.
// {"op": "quit"} ends the test, HZ_DRIVE_SECONDS (default 3600) at the latest. Touches go through SpringBoard's
// coordinate space, which is the screen's: XCUITest then does not wait for the app to go idle (a spinner keeps its
// display link running) and the touch lands on whatever is in front, as a finger's would.
//
//   {"op": "tap", "x": 201, "y": 770}                        a tap at screen points
//   {"op": "press", "x": …, "y": …, "seconds": 1.2}         a long press
//   {"op": "drag", "x": …, "y": …, "dx": 0, "dy": -300, "seconds": 0.25}
//   {"op": "type", "text": "…"}                               types into the field that has keyboard focus
//   {"op": "keyboard"}                                        {"visible": bool, "frame": [x, y, w, h], "keys": n}
//   {"op": "dialogs", "seconds": 30, "quiet": 4}             answers system dialogs (SystemDialogsUITests' labels)
//                                                             until none came up for `quiet` seconds: {"taps": […]};
//                                                             with "shots": "<dir>" a screenshot before every tap
//                                                             (`<dir>/dialog-<n>.png`)
//   {"op": "dump"}                                            the labels the app and SpringBoard expose
//   {"op": "state"} · {"op": "home"} · {"op": "activate"}

import XCTest

final class E2EDriverUITests: XCTestCase {
    private let app = XCUIApplication(bundleIdentifier: "ru.siriusfrk.hvatit")
    private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    /// XCTest issues recorded while a command ran: reported in its result instead of failing the whole drive.
    private var issues: [String] = []
    private var inCommand = false

    override func record(_ issue: XCTIssue) {
        if inCommand {
            issues.append(issue.compactDescription)
        } else {
            super.record(issue)
        }
    }

    func testDrive() throws {
        let env = ProcessInfo.processInfo.environment
        let dir = URL(fileURLWithPath: try XCTUnwrap(env["HZ_DRIVE_DIR"], "HZ_DRIVE_DIR: the command directory"))
        let seconds = Double(env["HZ_DRIVE_SECONDS"] ?? "") ?? 3600
        let files = FileManager.default
        try files.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data("\(ProcessInfo.processInfo.processIdentifier)\n".utf8).write(to: dir.appendingPathComponent("ready"))
        print("HZDRIVE ready \(dir.path)")
        let deadline = Date().addingTimeInterval(seconds)
        var n = 1
        while Date() < deadline {
            let file = dir.appendingPathComponent("cmd-\(n).json")
            guard let data = try? Data(contentsOf: file) else {
                Thread.sleep(forTimeInterval: 0.1)
                continue
            }
            let command = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
            let op = command["op"] as? String ?? ""
            issues = []
            var result: [String: Any]
            if op == "quit" {
                result = ["ok": true]
            } else {
                inCommand = true
                result = run(op, command)
                inCommand = false
            }
            if !issues.isEmpty {
                result["ok"] = false
                result["issues"] = issues
            }
            let out = (try? JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])) ?? Data("{}".utf8)
            let tmp = dir.appendingPathComponent(".res-\(n).json")
            try out.write(to: tmp)
            _ = try? files.removeItem(at: dir.appendingPathComponent("res-\(n).json"))
            try files.moveItem(at: tmp, to: dir.appendingPathComponent("res-\(n).json"))
            print("HZDRIVE \(n) \(op) → \(result["ok"] as? Bool == true ? "ok" : "failed")")
            n += 1
            if op == "quit" { break }
        }
        try? files.removeItem(at: dir.appendingPathComponent("ready"))
    }

    private func run(_ op: String, _ c: [String: Any]) -> [String: Any] {
        func number(_ key: String, _ fallback: Double = 0) -> Double { (c[key] as? NSNumber)?.doubleValue ?? fallback }
        switch op {
        case "tap":
            point(number("x"), number("y")).tap()
            return ["ok": true]
        case "press":
            point(number("x"), number("y")).press(forDuration: number("seconds", 1.2))
            return ["ok": true]
        case "drag":
            let from = point(number("x"), number("y"))
            let to = point(number("x") + number("dx"), number("y") + number("dy"))
            from.press(forDuration: number("seconds", 0.05), thenDragTo: to)
            return ["ok": true]
        case "type":
            let text = c["text"] as? String ?? ""
            // gpui-mobile's hidden text view (a UITextView) holds the focus while a gpui field is being edited.
            let field = app.textViews.firstMatch
            if field.exists, (field.value(forKey: "hasKeyboardFocus") as? Bool) == true {
                field.typeText(text)
                return ["ok": true, "into": "text view"]
            }
            app.typeText(text)
            return ["ok": true, "into": "app"]
        case "keyboard":
            let keyboard = app.keyboards.firstMatch
            guard keyboard.exists else { return ["ok": true, "visible": false] }
            let f = keyboard.frame
            return ["ok": true, "visible": f.height > 0, "frame": [f.minX, f.minY, f.width, f.height], "keys": keyboard.keys.count]
        case "dialogs":
            let shots = (c["shots"] as? String).map { URL(fileURLWithPath: $0, isDirectory: true) }
            return ["ok": true, "taps": answerDialogs(seconds: number("seconds", 30), quiet: number("quiet", 4), shots: shots)]
        case "dump":
            var out: [String: Any] = ["ok": true, "app": labels(app), "springboard": labels(springboard)]
            for bundle in c["bundles"] as? [String] ?? [] {
                let other = XCUIApplication(bundleIdentifier: bundle)
                out[bundle] = ["state": other.state.rawValue, "labels": labels(other)]
            }
            return out
        case "state":
            return ["ok": true, "state": app.state.rawValue, "foreground": app.state == .runningForeground]
        case "home":
            XCUIDevice.shared.press(.home)
            return ["ok": true]
        case "activate":
            app.activate()
            return ["ok": true, "foreground": app.wait(for: .runningForeground, timeout: 10)]
        default:
            return ["ok": false, "error": "unknown op «\(op)»"]
        }
    }

    /// A point of the screen in points, through SpringBoard (see the header).
    private func point(_ x: Double, _ y: Double) -> XCUICoordinate {
        springboard.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0)).withOffset(CGVector(dx: x, dy: y))
    }

    /// SystemDialogsUITests' tapper, bounded: stops once nothing came up for `quiet` seconds. `shots`: the screen as
    /// it was before each tap, numbered.
    private func answerDialogs(seconds: Double, quiet: Double, shots: URL?) -> [String] {
        let deadline = Date().addingTimeInterval(seconds)
        var last = Date()
        var taps: [String] = []
        var suppressed: [String: Int] = [:]
        var swipes = 0
        while Date() < deadline {
            if swipes > 0 {
                swipes -= 1
                app.swipeUp()
                Thread.sleep(forTimeInterval: 0.5)
                last = Date()
                continue
            }
            var tapped: String?
            for source in SystemDialogsUITests.sources {
                let application = source.bundle == "ru.siriusfrk.hvatit" ? app : XCUIApplication(bundleIdentifier: source.bundle)
                guard source.bundle == "com.apple.springboard" || application.state == .runningForeground else { continue }
                let labels = source.labels.filter { (suppressed[$0] ?? 0) == 0 }
                if let shots, SystemDialogsUITests.findFirst(in: application, labels: labels) {
                    try? FileManager.default.createDirectory(at: shots, withIntermediateDirectories: true)
                    let file = shots.appendingPathComponent(String(format: "dialog-%02d.png", taps.count + 1))
                    try? XCUIScreen.main.screenshot().pngRepresentation.write(to: file)
                }
                if let label = SystemDialogsUITests.tapFirst(in: application, labels: labels) {
                    tapped = "\(source.bundle): \(label)"
                    if SystemDialogsUITests.oneShot.contains(label) { suppressed[label] = 6 }
                    if SystemDialogsUITests.scrollAfter.contains(label) { swipes = 4 }
                    break
                }
            }
            for key in suppressed.keys { suppressed[key] = max(0, (suppressed[key] ?? 0) - 1) }
            guard let tapped else {
                if Date().timeIntervalSince(last) >= quiet { break }
                Thread.sleep(forTimeInterval: 0.5)
                continue
            }
            taps.append(tapped)
            print("HZTAP \(tapped)")
            last = Date()
            Thread.sleep(forTimeInterval: 1.0)
        }
        return taps
    }

    private func labels(_ application: XCUIApplication) -> [String] {
        guard let root = try? application.snapshot() else { return [] }
        var out: [String] = []
        var stack: [XCUIElementSnapshot] = [root]
        while let node = stack.popLast() {
            if !node.label.isEmpty {
                let f = node.frame
                out.append("\(node.elementType.rawValue) '\(node.label)' [\(Int(f.minX)),\(Int(f.minY)) \(Int(f.width))x\(Int(f.height))]")
            }
            stack.append(contentsOf: node.children)
        }
        return out
    }
}
