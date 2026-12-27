// On-device classification of library photos (BRIDGE.md "photos"): only food, receipts and scales ever leave the
// phone. Vision's VNClassifyImageRequest returns all of its 1303 labels for every image; an observation counts
// when it passes Apple's high-recall filter `hasMinimumPrecision(0.1, forRecall: 0.8)` and has a confidence of at
// least 0.03 — the filter alone lets some labels through at confidence 0.000 (`seafood` on a black frame, on a
// selfie), which would make every photo a meal.
//
//   food    = a generic food label (food, drink, dessert, fruit, …) or a dish/drink label with confidence ≥ 0.3,
//             unless a vegetation label (plant, grass, foliage, …) is at least twice as confident: a weak food label
//             among greenery is a fruit tree or a garden, not a meal (real photos: an orange tree gave
//             `poultry` 0.04 next to `grass` 0.96, a lemon tree `fruit` 0.27 next to `plant` 0.90; no meal photo
//             tried had any vegetation label pass the filter, salads included)
//   receipt = `receipt`, or `document`/`printed_page` with text on it (VNDetectTextRectanglesRequest)
//   scale   = `weight_scale`
//   other   = the rest (returned so the cursor moves, never exported)
//
// Order: receipt, then food, then scale. A kitchen scale with a plate on it is a meal. Rules are tuned with
// tools/classify on the input `input(from:)` gives the app (README.md, "Classification").

import CoreML
import ImageIO
import Photos
import UIKit
import Vision

enum AssetKind: String {
    case food, receipt, scale, other
}

struct Verdict {
    let kind: AssetKind
    let score: Double
    /// Top labels by confidence, at most 8.
    let labels: [(String, Double)]
}

enum PhotoClassifier {
    /// Labels that mean "something to eat or drink" by themselves (parents in Vision's taxonomy).
    static let generic: Set<String> = [
        "food", "drink", "dessert", "fruit", "vegetable", "baked_goods", "meat", "seafood", "poultry",
        "shellfish_prepared", "frozen_dessert", "candy", "citrus_fruit", "berry", "liquor", "beef", "grain",
    ]

    /// Dishes and drinks: specific enough to count from confidence 0.3.
    static let dishes: Set<String> = [
        "antipasti", "bacon", "bagel", "baklava", "biryani", "biscotti", "biscuit", "bread", "brownie", "bruschetta",
        "burrito", "cake", "cake_regular", "birthday_cake", "wedding_cake", "caprese", "casserole", "cereal", "cheese",
        "cheesecake", "chocolate", "coleslaw", "cookie", "crepe", "croissant", "cupcake", "curry", "donut", "dumpling",
        "egg", "falafel", "flan", "fondue", "fried_chicken", "fried_egg", "fries", "fruitcake", "gingerbread",
        "grilled_chicken", "guacamole", "gyoza", "ham", "hamburger", "hotdog", "hummus", "ice_cream", "jello", "kebab",
        "matzo", "meatball", "muffin", "naan", "nachos", "oatmeal", "omelet", "paella", "pancake", "pasta", "pastry",
        "pepperoni", "pie", "pierogi", "pita", "pizza", "popcorn", "popsicle", "pretzel", "pudding", "quesadilla",
        "ramen", "rice", "risotto", "salad", "salami", "samosa", "sandwich", "satay", "sauerkraut", "sausage",
        "scone", "scrambled_eggs", "shawarma", "souffle", "soup", "souvlaki", "spaghetti", "spareribs", "springroll",
        "steak", "stir_fry", "strudel", "sushi", "tabbouleh", "taco", "tapas", "tempura", "teriyaki", "tiramisu",
        "tortilla", "waffle", "white_bread", "wonton", "yogurt",
        "beer", "bubble_tea", "cocktail", "coffee", "juice", "margarita", "martini", "milkshake", "mojito",
        "red_wine", "sangria", "smoothie", "soda", "sparkling_wine", "tea_drink", "tequila", "white_wine", "wine",
    ]

    /// Plants and greenery in Vision's taxonomy (its fruit and vegetable labels are food, not this).
    static let vegetation: Set<String> = [
        "plant", "foliage", "flower", "grass", "shrub", "tree", "forest", "garden", "jungle", "moss", "ferns",
        "blossom", "branch", "cactus", "decorative_plant", "flower_arrangement", "orchard", "palm_tree", "oak_tree",
        "maple_tree", "eucalyptus_tree", "christmas_tree", "vegetation", "vineyard", "rice_field", "sunflower",
        "cornflower",
    ]

    static let dishThreshold: Float = 0.3
    static let minConfidence: Float = 0.03
    /// Food does not count when the strongest vegetation label is at least this many times as confident. Labels
    /// stay below 1, so food from 0.5 up is never vetoed (a meal on a lawn).
    static let vegetationVeto: Float = 2
    /// Text regions that make a `document` a receipt rather than a photo of a page with a picture.
    static let receiptTextRegions = 4
    /// The long edge the rules were tuned at (tools/classify feeds Vision through `input(from:)` as well).
    static let previewEdge = 512

    static func classify(_ asset: PHAsset) -> Verdict {
        #if targetEnvironment(simulator)
        if let verdict = SimulatorKinds.verdict(for: asset) { return verdict }
        #endif
        guard let image = PhotoScanner.classificationImage(of: asset, edge: previewEdge) else {
            return Verdict(kind: .other, score: 0, labels: [])
        }
        return classify(cgImage: image, orientation: .up)
    }

    /// What Vision gets from an image file: at most `edge` on the long side, orientation applied. ImageIO's plain
    /// thumbnail (the file's embedded one; for a JPEG without one ImageIO decodes the image) only when it is that
    /// large: a camera JPEG's EXIF thumbnail is 160 px and an iPhone HEIC's 320 px, at which dishes and receipts
    /// come out as `other`. Otherwise the photo itself, which ImageIO decodes subsampled. `thumbnail` tells which.
    static func input(from source: CGImageSource, edge: Int = previewEdge) -> (image: CGImage, thumbnail: Bool)? {
        let plain: [CFString: Any] = [
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: edge,
        ]
        if let thumbnail = CGImageSourceCreateThumbnailAtIndex(source, 0, plain as CFDictionary),
           max(thumbnail.width, thumbnail.height) >= min(edge, longEdge(source) ?? edge) {
            return (thumbnail, true)
        }
        let decoded: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: edge,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, decoded as CFDictionary) else { return nil }
        return (image, false)
    }

    /// The long side of the image itself, from its properties.
    private static func longEdge(_ source: CGImageSource) -> Int? {
        guard let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue else { return nil }
        return max(width, height)
    }

    /// Draws a UIImage (orientation applied) into a plain bitmap Vision can read.
    static func upright(_ image: UIImage) -> CGImage? {
        let size = image.size
        guard size.width > 0, size.height > 0 else { return nil }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(size: size, format: format).image { _ in
            image.draw(in: CGRect(origin: .zero, size: size))
        }.cgImage
    }

    static func classify(cgImage: CGImage, orientation: CGImagePropertyOrientation) -> Verdict {
        let handler = VNImageRequestHandler(cgImage: cgImage, orientation: orientation, options: [:])
        let classify = VNClassifyImageRequest()
        classify.preferBackgroundProcessing = true
        placeCompute(classify)
        do {
            try handler.perform([classify])
        } catch {
            Log.bridge.error("Vision classification failed: \(error.localizedDescription, privacy: .public)")
            return Verdict(kind: .other, score: 0, labels: [])
        }
        let observations = classify.results ?? []
        let labels = observations
            .sorted { $0.confidence > $1.confidence }
            .prefix(8)
            .map { ($0.identifier, rounded($0.confidence)) }
        let passing = observations.filter { $0.confidence >= minConfidence && $0.hasMinimumPrecision(0.1, forRecall: 0.8) }

        func best(_ match: (VNClassificationObservation) -> Bool) -> Float {
            passing.filter(match).map(\.confidence).max() ?? 0
        }
        let receipt = best { $0.identifier == "receipt" }
        let document = best { $0.identifier == "document" || $0.identifier == "printed_page" }
        let edible = max(
            best { generic.contains($0.identifier) },
            best { dishes.contains($0.identifier) && $0.confidence >= dishThreshold }
        )
        let greenery = best { vegetation.contains($0.identifier) }
        let food = edible > 0 && greenery >= vegetationVeto * edible ? 0 : edible
        let scale = best { $0.identifier == "weight_scale" }

        if receipt > 0 {
            return Verdict(kind: .receipt, score: rounded(receipt), labels: labels)
        }
        if document > 0, hasText(handler) {
            return Verdict(kind: .receipt, score: rounded(document), labels: labels)
        }
        if food > 0 {
            return Verdict(kind: .food, score: rounded(food), labels: labels)
        }
        if scale > 0 {
            return Verdict(kind: .scale, score: rounded(scale), labels: labels)
        }
        return Verdict(kind: .other, score: rounded(1 - max(food, receipt, document, scale)), labels: labels)
    }

    private static func hasText(_ handler: VNImageRequestHandler) -> Bool {
        let text = VNDetectTextRectanglesRequest()
        text.preferBackgroundProcessing = true
        placeCompute(text)
        do {
            try handler.perform([text])
        } catch {
            return false
        }
        return (text.results?.count ?? 0) >= receiptTextRegions
    }

    /// Where Vision runs its model. The Simulator has no GPU/Neural Engine context for it ("Failed to create
    /// espresso context"): CPU. In the background no GPU work is allowed: the Neural Engine, else the CPU. In the
    /// foreground Vision chooses.
    private static func placeCompute(_ request: VNRequest) {
        #if targetEnvironment(simulator)
        let preferred: [(MLComputeDevice) -> Bool] = [isCPU]
        #else
        guard !AppState.isForeground else { return }
        let preferred: [(MLComputeDevice) -> Bool] = [isNeuralEngine, isCPU]
        #endif
        guard let stages = try? request.supportedComputeStageDevices else { return }
        for (stage, devices) in stages {
            for wanted in preferred {
                if let device = devices.first(where: wanted) {
                    request.setComputeDevice(device, for: stage)
                    break
                }
            }
        }
    }

    private static func isCPU(_ device: MLComputeDevice) -> Bool {
        if case .cpu = device { return true }
        return false
    }

    private static func isNeuralEngine(_ device: MLComputeDevice) -> Bool {
        if case .neuralEngine = device { return true }
        return false
    }

    private static func rounded(_ value: Float) -> Double {
        (Double(value) * 1000).rounded() / 1000
    }
}

extension CGImagePropertyOrientation {
    init(_ orientation: UIImage.Orientation) {
        switch orientation {
        case .up: self = .up
        case .down: self = .down
        case .left: self = .left
        case .right: self = .right
        case .upMirrored: self = .upMirrored
        case .downMirrored: self = .downMirrored
        case .leftMirrored: self = .leftMirrored
        case .rightMirrored: self = .rightMirrored
        @unknown default: self = .up
        }
    }
}

#if targetEnvironment(simulator)
/// Vision cannot classify in the iOS Simulator (27.3): the default and GPU devices fail with "Failed to create
/// espresso context" and the CPU device answers the same labels for every image (those of a black frame), so
/// every photo there is `other`. For end-to-end runs of the photo loop in the simulator, `HZ_SIM_PHOTO_KINDS=1`
/// takes the kind from the photo's file name instead (food words, "receipt"/"чек", "scale"/"весы"). Devices
/// never get here.
enum SimulatorKinds {
    static let enabled = ProcessInfo.processInfo.environment["HZ_SIM_PHOTO_KINDS"] == "1"
    private static let warned: Void = {
        Log.bridge.warning("Vision does not classify in the simulator: photos come out as `other` (HZ_SIM_PHOTO_KINDS=1 classifies by file name)")
    }()

    static let words: [(AssetKind, [String])] = [
        (.receipt, ["receipt", "чек"]),
        (.scale, ["scale", "весы"]),
        (.food, ["food", "meal", "borscht", "salad", "soup", "bread", "syrniki", "oatmeal", "coffee", "tea", "sandwich",
                 "еда", "завтрак", "обед", "ужин"]),
    ]

    static func verdict(for asset: PHAsset) -> Verdict? {
        guard enabled else {
            _ = warned
            return nil
        }
        let name = (PHAssetResource.assetResources(for: asset).first?.originalFilename ?? "").lowercased()
        for (kind, keys) in words {
            if let key = keys.first(where: { name.contains($0) }) {
                return Verdict(kind: kind, score: 1, labels: [("simulator:\(key)", 1)])
            }
        }
        return Verdict(kind: .other, score: 1, labels: [("simulator:\(name)", 1)])
    }
}
#endif
