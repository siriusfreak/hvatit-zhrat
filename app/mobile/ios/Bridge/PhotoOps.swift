// photos.* — library access (read-write authorization, including limited), the scan for new meal photos, the
// export of one photo as a JPEG for upload, and the deletion of a batch of confirmed meals' photos (one system
// confirmation, into Recently Deleted). Classification lives in PhotoClassifier.swift.

import ImageIO
import Photos
import PhotosUI
import UIKit

enum PhotoOps {
    static func register(_ table: inout [String: Bridge.Handler]) {
        table["photos.status"] = { _ in status() }
        table["photos.request"] = { _ in await request() }
        table["photos.manage_limited"] = { _ in try await manageLimited() }
        table["photos.scan"] = { args in try await scan(args) }
        table["photos.export"] = { args in try await export(args) }
        table["photos.delete"] = { args in try await delete(args) }
    }

    static func name(_ status: PHAuthorizationStatus) -> String {
        switch status {
        case .notDetermined: return "not_determined"
        case .restricted: return "restricted"
        case .denied: return "denied"
        case .authorized: return "authorized"
        case .limited: return "limited"
        @unknown default: return "denied"
        }
    }

    static func status() -> JSONObject {
        let status = PHPhotoLibrary.authorizationStatus(for: .readWrite)
        LibraryObserver.shared.startIfAllowed(status)
        // iOS can always scan the library itself once allowed: no picker-only build like Android's `play`. And it
        // deletes any number of assets behind one system confirmation.
        return ["status": name(status), "auto_supported": true, "delete_supported": true]
    }

    static func request() async -> JSONObject {
        let status = await PHPhotoLibrary.requestAuthorization(for: .readWrite)
        LibraryObserver.shared.startIfAllowed(status)
        return ["status": name(status), "auto_supported": true, "delete_supported": true]
    }

    @MainActor
    static func manageLimited() async throws -> JSONObject {
        guard PHPhotoLibrary.authorizationStatus(for: .readWrite) == .limited else {
            throw BridgeError.unavailable(L10n.tr("Доступ к фото не ограничен выбором: менять нечего", "Photo access isn't limited to a selection: nothing to change"))
        }
        let top = try Presenter.topViewController()
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            PHPhotoLibrary.shared().presentLimitedLibraryPicker(from: top) { _ in continuation.resume() }
        }
        return [:]
    }

    static func allowed() throws {
        switch PHPhotoLibrary.authorizationStatus(for: .readWrite) {
        case .authorized, .limited: return
        case .notDetermined: throw BridgeError.denied(L10n.tr("Доступ к фото ещё не запрошен", "Photo access hasn't been requested yet"))
        case .restricted: throw BridgeError.denied(L10n.tr("Доступ к фото запрещён ограничениями устройства", "Photo access is blocked by the device's restrictions"))
        default: throw BridgeError.denied(L10n.tr("Нет доступа к фото: его можно включить в настройках", "No access to photos: you can turn it on in Settings"))
        }
    }

    static func scan(_ args: Args) async throws -> JSONObject {
        try allowed()
        let since = try args.int64("since_ms", default: 0)
        let limit = min(max(try args.int("limit", default: 200), 1), 1000)
        let cursor = try ScanCursor(encoded: args.optionalString("cursor") ?? "")
        return try await Work.run { try PhotoScanner.scan(since: since, cursor: cursor, limit: limit) }
    }

    static func export(_ args: Args) async throws -> JSONObject {
        try allowed()
        let id = try args.string("id")
        let maxEdge = min(max(try args.int("max_edge", default: 2048), 64), 8192)
        let quality = min(max(try args.double("quality", default: 0.85), 0.1), 1.0)
        return try await Work.run {
            guard let asset = PHAsset.fetchAssets(withLocalIdentifiers: [id], options: nil).firstObject else {
                throw BridgeError.notFound(L10n.tr("Фото не найдено: возможно, его удалили", "Photo not found: it may have been deleted"))
            }
            let data = try PhotoScanner.originalData(of: asset)
            let file = try ImageFiles.writeJPEG(data: data, maxEdge: maxEdge, quality: quality, folder: "export")
            return file.json
        }
    }
}

extension PhotoOps {
    /// `photos.delete`: the assets go to Recently Deleted (30 days) after ONE system alert for all of them. Rust calls
    /// it only with photos of confirmed meals, only in the foreground; this side checks again what only it can see:
    /// - an id the library no longer has, or whose creation time is not the scan's `taken_ms` any more (the
    ///   fingerprint), is `missing`;
    /// - a photo the person kept for something else is `kept` and left alone: a favourite, an edited one
    ///   (`hasAdjustments`), one in any album;
    /// - the app not on screen: `not_shown`, nothing asked;
    /// - «Не разрешать» is `cancelled`; any other error after the alert could have been shown makes the photos
    ///   still there `failed` (never asked about again), those gone `deleted`.
    /// Not detectable through PhotoKit: who contributed a photo to an iCloud Shared Library (deleting it removes it
    /// for every participant); DESIGN.md S32 says so next to the switch.
    static func delete(_ args: Args) async throws -> JSONObject {
        try allowed()
        let ids = try args.strings("ids")
        let times = (args.raw["taken_ms"] as? [Any] ?? []).map { ($0 as? NSNumber)?.int64Value ?? 0 }
        var expected: [String: Int64] = [:]
        for (i, id) in ids.enumerated() where !id.isEmpty {
            expected[id] = i < times.count ? times[i] : 0
        }
        if expected.isEmpty { return ["deleted": [String](), "missing": [String]()] }
        let onScreen = await MainActor.run { UIApplication.shared.applicationState == .active }
        if !onScreen { return ["deleted": [String](), "missing": [String](), "not_shown": true] }
        let unique = Array(expected.keys)
        let fetched = PHAsset.fetchAssets(withLocalIdentifiers: unique, options: nil)
        var targets: [PHAsset] = []
        var missing: [String] = []
        var kept: [String] = []
        var seen = Set<String>()
        fetched.enumerateObjects { asset, _, _ in
            let id = asset.localIdentifier
            seen.insert(id)
            // Fail closed: no fingerprint, or another time than the scan saw, is not this photo.
            guard let want = expected[id], want > 0, let created = asset.creationDate, created.ms == want else {
                missing.append(id)
                return
            }
            if keptForSomethingElse(asset) {
                kept.append(id)
            } else {
                targets.append(asset)
            }
        }
        missing += unique.filter { !seen.contains($0) }
        if targets.isEmpty { return ["deleted": [String](), "missing": missing, "kept": kept] }
        let asked = targets.map(\.localIdentifier)
        let doomed = targets as NSArray
        do {
            try await PHPhotoLibrary.shared().performChanges {
                PHAssetChangeRequest.deleteAssets(doomed)
            }
        } catch {
            let ns = error as NSError
            // «Не разрешать»: PHPhotosError.userCancelled; older systems answered NSCocoaErrorDomain -1.
            if (ns.domain == PHPhotosErrorDomain && ns.code == PHPhotosError.userCancelled.rawValue)
                || (ns.domain == NSCocoaErrorDomain && ns.code == -1) {
                throw BridgeError.cancelled(L10n.tr("Фото не удалены: удаление отменено", "Photos not deleted: the deletion was cancelled"))
            }
            if ns.domain == PHPhotosErrorDomain, ns.code == PHPhotosError.accessUserDenied.rawValue {
                throw BridgeError.denied(L10n.tr("Нет доступа к фото на изменение", "No permission to change photos"))
            }
            // The alert may have been shown: never a second one for these. What is gone was deleted, the rest failed.
            NSLog("photos.delete: %@", ns.description)
            var still = Set<String>()
            PHAsset.fetchAssets(withLocalIdentifiers: asked, options: nil).enumerateObjects { asset, _, _ in
                still.insert(asset.localIdentifier)
            }
            return [
                "deleted": asked.filter { !still.contains($0) },
                "missing": missing,
                "kept": kept,
                "failed": asked.filter { still.contains($0) },
            ]
        }
        return ["deleted": asked, "missing": missing, "kept": kept]
    }

    /// The person kept it for something else: a favourite, edited, or in any album of the library.
    private static func keptForSomethingElse(_ asset: PHAsset) -> Bool {
        if asset.isFavorite || asset.hasAdjustments { return true }
        return PHAssetCollection.fetchAssetCollectionsContaining(asset, with: .album, options: nil).count > 0
    }
}

/// The scan position: the creation time of the last asset examined (exact, as the bits of its Double) and the
/// identifiers examined at exactly that time, so assets with equal timestamps (bursts, imports) are neither lost
/// nor repeated. Opaque to Rust: base64 of a small JSON object.
struct ScanCursor {
    var date: Date
    var ids: [String]

    init(date: Date, ids: [String]) {
        self.date = date
        self.ids = ids
    }

    /// Nil for an empty string (a first scan from `since_ms`).
    init?(encoded: String) throws {
        if encoded.isEmpty { return nil }
        guard let data = Data(base64Encoded: encoded),
              let object = try? JSONSerialization.jsonObject(with: data) as? JSONObject,
              object["v"] as? Int == 1,
              let bitsText = object["t"] as? String, let bits = UInt64(bitsText, radix: 16),
              let ids = object["ids"] as? [String] else {
            throw BridgeError.invalidArgs(L10n.tr("Неверный курсор сканирования", "Invalid scan cursor"))
        }
        date = Date(timeIntervalSince1970: Double(bitPattern: bits))
        self.ids = ids
    }

    var encoded: String {
        let object: JSONObject = ["v": 1, "t": String(date.timeIntervalSince1970.bitPattern, radix: 16), "ids": ids]
        let data = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])) ?? Data()
        return data.base64EncodedString()
    }
}

enum PhotoScanner {
    /// A scan stops after this long and reports `more`: a BGAppRefreshTask has about 30 s for everything.
    static let budget: TimeInterval = 20

    static func scan(since: Int64, cursor: ScanCursor?, limit: Int) throws -> JSONObject {
        let options = PHFetchOptions()
        options.includeAssetSourceTypes = [.typeUserLibrary]
        options.sortDescriptors = [NSSortDescriptor(key: "creationDate", ascending: true)]
        if let cursor {
            options.predicate = NSPredicate(format: "creationDate >= %@", cursor.date as NSDate)
        } else {
            options.predicate = NSPredicate(format: "creationDate > %@", Date(ms: since) as NSDate)
        }
        let result = PHAsset.fetchAssets(with: .image, options: options)

        var position = cursor
        var assets: [JSONObject] = []
        var examined = 0
        var index = 0
        let started = Date()
        while index < result.count, examined < limit, Date().timeIntervalSince(started) < budget {
            let asset = result.object(at: index)
            index += 1
            guard let created = asset.creationDate else { continue }
            if let cursor, created == cursor.date, cursor.ids.contains(asset.localIdentifier) { continue }
            examined += 1
            if let current = position, current.date == created {
                position?.ids.append(asset.localIdentifier)
            } else {
                position = ScanCursor(date: created, ids: [asset.localIdentifier])
            }
            // Screenshots never leave the phone; the cursor still moves past them.
            if asset.mediaSubtypes.contains(.photoScreenshot) { continue }
            assets.append(describe(asset, created: created))
        }
        let next = position ?? ScanCursor(date: Date(ms: since), ids: [])
        return ["assets": assets, "cursor": next.encoded, "more": index < result.count]
    }

    private static func describe(_ asset: PHAsset, created: Date) -> JSONObject {
        let verdict = PhotoClassifier.classify(asset)
        return [
            "id": asset.localIdentifier,
            "taken_ms": created.ms,
            "width": asset.pixelWidth,
            "height": asset.pixelHeight,
            "kind": verdict.kind.rawValue,
            "score": verdict.score,
            "labels": verdict.labels.map { [$0.0, $0.1] },
            "screenshot": false,
            "burst": asset.burstIdentifier ?? "",
        ]
    }

    /// The original bytes (HEIC or JPEG), downloading from iCloud when the library keeps only a preview.
    static func originalData(of asset: PHAsset) throws -> Data {
        let options = PHImageRequestOptions()
        options.isSynchronous = true
        options.isNetworkAccessAllowed = true
        options.deliveryMode = .highQualityFormat
        options.version = .current
        var data: Data?
        var info: [AnyHashable: Any]?
        PHImageManager.default().requestImageDataAndOrientation(for: asset, options: options) { d, _, _, i in
            data = d
            info = i
        }
        if let data { return data }
        if let error = info?[PHImageErrorKey] as? Error {
            throw BridgeError.unavailable(L10n.tr("Не удалось прочитать фото: \(error.localizedDescription)", "Couldn't read the photo: \(error.localizedDescription)"))
        }
        if (info?[PHImageCancelledKey] as? Bool) == true { throw BridgeError.cancelled() }
        throw BridgeError.unavailable(L10n.tr("Фото недоступно (не загрузилось из iCloud?)", "The photo is unavailable (not downloaded from iCloud?)"))
    }

    /// A small upright bitmap for on-device classification. First from the original bytes on the phone, through
    /// `PhotoClassifier.input(from:)` (the decode tools/classify tunes the rules with). PhotoKit's own previews come
    /// back black to Vision in the simulator (IOSurface-backed images; every photo classified like a night sky), so
    /// they are only the fallback for photos whose original is in iCloud.
    static func classificationImage(of asset: PHAsset, edge: Int) -> CGImage? {
        if let data = localData(of: asset), let source = CGImageSourceCreateWithData(data as CFData, nil),
           let input = PhotoClassifier.input(from: source, edge: edge) {
            return input.image
        }
        guard let preview = preview(of: asset, edge: CGFloat(edge)) else { return nil }
        return PhotoClassifier.upright(preview)
    }

    /// The original bytes when they are on the phone; nil when only iCloud has them (no download in a scan).
    private static func localData(of asset: PHAsset) -> Data? {
        let options = PHImageRequestOptions()
        options.isSynchronous = true
        options.isNetworkAccessAllowed = false
        options.deliveryMode = .highQualityFormat
        options.version = .current
        var data: Data?
        PHImageManager.default().requestImageDataAndOrientation(for: asset, options: options) { d, _, _, _ in data = d }
        return data
    }

    /// PhotoKit's sized rendition, downloading a preview from iCloud when needed.
    private static func preview(of asset: PHAsset, edge: CGFloat) -> UIImage? {
        let options = PHImageRequestOptions()
        options.isSynchronous = true
        options.isNetworkAccessAllowed = true
        options.deliveryMode = .highQualityFormat
        options.resizeMode = .fast
        var image: UIImage?
        PHImageManager.default().requestImage(
            for: asset, targetSize: CGSize(width: edge, height: edge), contentMode: .aspectFit, options: options
        ) { result, _ in image = result }
        return image
    }
}

/// `photos_changed` while the app runs. Coalesced: one event per burst of library changes.
final class LibraryObserver: NSObject, PHPhotoLibraryChangeObserver {
    static let shared = LibraryObserver()

    private let lock = NSLock()
    private var registered = false
    private var pending = false

    /// Registering before authorization would prompt for it, so this waits until access exists.
    func startIfAllowed(_ status: PHAuthorizationStatus) {
        guard status == .authorized || status == .limited else { return }
        lock.lock()
        let first = !registered
        registered = true
        lock.unlock()
        if first { PHPhotoLibrary.shared().register(self) }
    }

    func photoLibraryDidChange(_ changeInstance: PHChange) {
        lock.lock()
        let schedule = !pending
        pending = true
        lock.unlock()
        guard schedule else { return }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 2) { [weak self] in
            guard let self else { return }
            self.lock.lock()
            self.pending = false
            self.lock.unlock()
            Events.post("photos_changed")
        }
    }
}
