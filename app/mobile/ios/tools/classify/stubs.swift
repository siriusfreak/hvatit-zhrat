// Stand-ins for the app types Bridge/PhotoClassifier.swift uses, so the classifier builds as a Mac Catalyst tool.
import CoreGraphics
import os
import Photos

enum Log {
    static let bridge = Logger(subsystem: "ru.siriusfrk.hvatit", category: "classify-tool")
}

enum AppState {
    static var isForeground = true
}

enum PhotoScanner {
    static func classificationImage(of asset: PHAsset, edge: Int) -> CGImage? { nil }
}
