// photos.pick (PHPickerViewController: runs out of process, needs no photo permission) and camera.capture
// (UIImagePickerController). Both hand Rust JPEGs ≤ 2048 px in Caches.

import AVFoundation
import Photos
import PhotosUI
import UIKit
import UniformTypeIdentifiers

enum PickerOps {
    static let maxEdge = 2048
    static let quality = 0.85

    static func register(_ table: inout [String: Bridge.Handler]) {
        table["photos.pick"] = { args in try await pick(args) }
        table["camera.capture"] = { _ in try await capture() }
    }

    static func pick(_ args: Args) async throws -> JSONObject {
        let max = min(Swift.max(try args.int("max", default: 10), 1), 50)
        let results = try await PickerSession.shared.pick(max: max)
        var items: [JSONObject] = []
        for result in results {
            items.append(try await convert(result))
        }
        return ["items": items]
    }

    private static func convert(_ result: PHPickerResult) async throws -> JSONObject {
        let provider = result.itemProvider
        guard provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) else {
            throw BridgeError.invalidArgs("Выбранный файл — не изображение")
        }
        var file: ImageFile = try await withCheckedThrowingContinuation { continuation in
            // The URL is valid only inside the handler: convert right there.
            _ = provider.loadFileRepresentation(forTypeIdentifier: UTType.image.identifier) { url, error in
                guard let url else {
                    continuation.resume(throwing: BridgeError.internal("Не удалось получить фото: \(error?.localizedDescription ?? "нет файла")"))
                    return
                }
                do {
                    continuation.resume(returning: try ImageFiles.writeJPEG(url: url, maxEdge: maxEdge, quality: quality, folder: "picked"))
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
        if file.takenMs == nil, let id = result.assetIdentifier, PHPhotoLibrary.authorizationStatus(for: .readWrite) == .authorized,
           let created = PHAsset.fetchAssets(withLocalIdentifiers: [id], options: nil).firstObject?.creationDate {
            file.takenMs = created.ms
        }
        return file.json
    }

    static func capture() async throws -> JSONObject {
        let image = try await CameraSession.shared.capture()
        var file = try await Work.run { try ImageFiles.writeJPEG(image: image, maxEdge: maxEdge, quality: quality, folder: "camera") }
        file.takenMs = Date().ms
        return file.json
    }
}

@MainActor
final class PickerSession: NSObject, PHPickerViewControllerDelegate {
    static let shared = PickerSession()

    private var continuation: CheckedContinuation<[PHPickerResult], Error>?

    func pick(max: Int) async throws -> [PHPickerResult] {
        guard continuation == nil else { throw BridgeError.unavailable("Выбор фото уже открыт") }
        var configuration = PHPickerConfiguration(photoLibrary: .shared())
        configuration.selectionLimit = max
        configuration.filter = .images
        configuration.preferredAssetRepresentationMode = .current
        configuration.selection = .ordered
        let picker = PHPickerViewController(configuration: configuration)
        picker.delegate = self
        return try await withCheckedThrowingContinuation { continuation in
            self.continuation = continuation
            do {
                try Presenter.present(picker)
            } catch {
                self.continuation = nil
                continuation.resume(throwing: error)
            }
        }
    }

    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        picker.dismiss(animated: true)
        let continuation = self.continuation
        self.continuation = nil
        // An empty selection is not an error: the person closed the sheet, there is nothing to add.
        continuation?.resume(returning: results)
    }
}

@MainActor
final class CameraSession: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
    static let shared = CameraSession()

    private var continuation: CheckedContinuation<UIImage, Error>?

    func capture() async throws -> UIImage {
        guard UIImagePickerController.isSourceTypeAvailable(.camera) else {
            throw BridgeError.unavailable("На этом устройстве нет камеры")
        }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: break
        case .notDetermined:
            guard await AVCaptureDevice.requestAccess(for: .video) else { throw BridgeError.denied("Нет доступа к камере") }
        case .denied: throw BridgeError.denied("Нет доступа к камере: его можно включить в настройках")
        case .restricted: throw BridgeError.denied("Камера запрещена ограничениями устройства")
        @unknown default: throw BridgeError.denied("Нет доступа к камере")
        }
        guard continuation == nil else { throw BridgeError.unavailable("Камера уже открыта") }
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.mediaTypes = [UTType.image.identifier]
        picker.cameraCaptureMode = .photo
        picker.delegate = self
        return try await withCheckedThrowingContinuation { continuation in
            self.continuation = continuation
            do {
                try Presenter.present(picker)
            } catch {
                self.continuation = nil
                continuation.resume(throwing: error)
            }
        }
    }

    func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
        picker.dismiss(animated: true)
        let continuation = self.continuation
        self.continuation = nil
        if let image = info[.originalImage] as? UIImage {
            continuation?.resume(returning: image)
        } else {
            continuation?.resume(throwing: BridgeError.internal("Камера не вернула снимок"))
        }
    }

    func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
        picker.dismiss(animated: true)
        let continuation = self.continuation
        self.continuation = nil
        continuation?.resume(throwing: BridgeError.cancelled("Съёмка отменена"))
    }
}
