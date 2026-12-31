// JPEG files for upload: decoded and downscaled by ImageIO (subsampled decode of HEIC/JPEG, orientation
// applied), re-encoded without metadata (no GPS leaves the phone), written into Caches.

import ImageIO
import UIKit
import UniformTypeIdentifiers

struct ImageFile {
    let url: URL
    let width: Int
    let height: Int
    let bytes: Int
    /// Capture time from EXIF, when the source carried one.
    var takenMs: Int64?

    var json: JSONObject {
        var object: JSONObject = ["path": url.path, "width": width, "height": height, "bytes": bytes]
        object["taken_ms"] = takenMs.map { NSNumber(value: $0) } ?? NSNull()
        return object
    }
}

enum ImageFiles {
    static func writeJPEG(data: Data, maxEdge: Int, quality: Double, folder: String) throws -> ImageFile {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else {
            throw BridgeError.internal(L10n.tr("Не удалось прочитать изображение", "Couldn't read the image"))
        }
        return try writeJPEG(source: source, maxEdge: maxEdge, quality: quality, folder: folder)
    }

    static func writeJPEG(url: URL, maxEdge: Int, quality: Double, folder: String) throws -> ImageFile {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else {
            throw BridgeError.internal(L10n.tr("Не удалось прочитать изображение", "Couldn't read the image"))
        }
        return try writeJPEG(source: source, maxEdge: maxEdge, quality: quality, folder: folder)
    }

    static func writeJPEG(source: CGImageSource, maxEdge: Int, quality: Double, folder: String) throws -> ImageFile {
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxEdge,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            throw BridgeError.internal(L10n.tr("Не удалось уменьшить изображение", "Couldn't shrink the image"))
        }
        var file = try write(image, quality: quality, folder: folder)
        file.takenMs = captureTime(source)
        return file
    }

    /// The camera's UIImage: drawn upright at most `maxEdge` on the long side.
    static func writeJPEG(image: UIImage, maxEdge: Int, quality: Double, folder: String) throws -> ImageFile {
        let size = image.size
        let longest = max(size.width, size.height)
        guard longest > 0 else { throw BridgeError.internal(L10n.tr("Пустой снимок", "Empty picture")) }
        let scale = min(1, CGFloat(maxEdge) / longest)
        let target = CGSize(width: (size.width * scale).rounded(), height: (size.height * scale).rounded())
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        let upright = UIGraphicsImageRenderer(size: target, format: format).image { _ in
            image.draw(in: CGRect(origin: .zero, size: target))
        }
        guard let cgImage = upright.cgImage else { throw BridgeError.internal(L10n.tr("Не удалось подготовить снимок", "Couldn't prepare the picture")) }
        return try write(cgImage, quality: quality, folder: folder)
    }

    private static func write(_ image: CGImage, quality: Double, folder: String) throws -> ImageFile {
        let dir = try AppPaths.cache(folder)
        let url = dir.appendingPathComponent(UUID().uuidString.lowercased()).appendingPathExtension("jpg")
        guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString, 1, nil) else {
            throw BridgeError.internal(L10n.tr("Не удалось создать файл JPEG", "Couldn't create the JPEG file"))
        }
        let properties: [CFString: Any] = [kCGImageDestinationLossyCompressionQuality: quality]
        CGImageDestinationAddImage(destination, image, properties as CFDictionary)
        guard CGImageDestinationFinalize(destination) else {
            try? FileManager.default.removeItem(at: url)
            throw BridgeError.internal(L10n.tr("Не удалось записать JPEG", "Couldn't write the JPEG"))
        }
        let bytes = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
        return ImageFile(url: url, width: image.width, height: image.height, bytes: bytes, takenMs: nil)
    }

    /// EXIF DateTimeOriginal (+ OffsetTimeOriginal when present, else the phone's time zone).
    static func captureTime(_ source: CGImageSource) -> Int64? {
        guard let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let exif = properties[kCGImagePropertyExifDictionary] as? [CFString: Any],
              let text = exif[kCGImagePropertyExifDateTimeOriginal] as? String else { return nil }
        let offset = exif[kCGImagePropertyExifOffsetTimeOriginal] as? String
        return parseExifDate(text, offset: offset)?.ms
    }

    /// "2026:12:26 13:05:09" with an optional "+01:00".
    static func parseExifDate(_ text: String, offset: String?) -> Date? {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        if let offset, let zone = timeZone(offset) {
            formatter.timeZone = zone
        } else {
            formatter.timeZone = .current
        }
        formatter.dateFormat = "yyyy:MM:dd HH:mm:ss"
        return formatter.date(from: String(text.prefix(19)))
    }

    private static func timeZone(_ offset: String) -> TimeZone? {
        let parts = offset.trimmingCharacters(in: .whitespaces)
        guard parts.count == 6, let sign = parts.first, sign == "+" || sign == "-" else { return nil }
        let digits = parts.dropFirst().split(separator: ":")
        guard digits.count == 2, let h = Int(digits[0]), let m = Int(digits[1]) else { return nil }
        let seconds = (h * 3600 + m * 60) * (sign == "-" ? -1 : 1)
        return TimeZone(secondsFromGMT: seconds)
    }
}
