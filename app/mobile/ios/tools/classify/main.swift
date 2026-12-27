// Runs the app's photo classifier (Bridge/PhotoClassifier.swift, unchanged) on image files with the Mac's Vision:
// the iOS Simulator cannot classify (README.md, "Photos"), so rules are tuned here. The input is the app's own:
// `PhotoClassifier.input(from:)` on the file's bytes, as the scan does with a photo's original. One line per file:
// name, kind, score, what Vision got (size; ImageIO's plain thumbnail or the decoded photo), the top labels.
//
// HZ_CLASSIFY_EDGE=<px> feeds a smaller input instead (how much the rules lose on small thumbnails).
import Foundation
import ImageIO

let edge = Int(ProcessInfo.processInfo.environment["HZ_CLASSIFY_EDGE"] ?? "") ?? PhotoClassifier.previewEdge
var failed = false
for path in CommandLine.arguments.dropFirst() {
    guard let data = FileManager.default.contents(atPath: path),
          let source = CGImageSourceCreateWithData(data as CFData, nil),
          let input = PhotoClassifier.input(from: source, edge: edge) else {
        FileHandle.standardError.write(Data("\(path): not an image\n".utf8))
        failed = true
        continue
    }
    let verdict = PhotoClassifier.classify(cgImage: input.image, orientation: .up)
    let labels = verdict.labels.prefix(5).map { "\($0.0) \(String(format: "%.2f", $0.1))" }.joined(separator: ", ")
    let name = (path as NSString).lastPathComponent
    let size = "\(input.image.width)x\(input.image.height) \(input.thumbnail ? "thumbnail" : "decoded")"
    print([
        name.padding(toLength: 24, withPad: " ", startingAt: 0),
        verdict.kind.rawValue.padding(toLength: 8, withPad: " ", startingAt: 0),
        String(format: "%.3f", verdict.score),
        size.padding(toLength: 18, withPad: " ", startingAt: 0),
        labels,
    ].joined(separator: " "))
}
exit(failed ? 1 : 0)
