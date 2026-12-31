// health.* — Apple Health (BRIDGE.md "health", ADR A14).
//
// Writes: each meal is one HKCorrelation of type food (sync identifier `hvatit:meal:<id>`, version = the meal's
// change_seq) holding energy/protein/fat/carbohydrates/fiber samples with sync identifiers `<sync_id>:<nutrient>`;
// a save with a higher version replaces the stored objects. Water is plain dietaryWater samples.
// Reads exclude the app's own source: weight, workouts (with active energy and distance), daily steps and
// active energy.

import HealthKit
import UIKit

enum HealthOps {
    static let store = HKHealthStore()

    static func register(_ table: inout [String: Bridge.Handler]) {
        table["health.status"] = { _ in await status() }
        table["health.request"] = { args in try await request(args) }
        table["health.write_meals"] = { args in try await writeMeals(args) }
        table["health.delete_meals"] = { args in try await deleteMeals(args) }
        table["health.write_water"] = { args in try await writeWater(args) }
        table["health.delete_water"] = { args in try await deleteWater(args) }
        table["health.read_weights"] = { args in try await readWeights(args) }
        table["health.read_workouts"] = { args in try await readWorkouts(args) }
        table["health.read_daily"] = { args in try await readDaily(args) }
        table["health.open"] = { _ in try await open() }
    }

    // MARK: types

    /// Nutrients of a meal: identifier, sync-id suffix, unit, the HealthMeal field.
    static let nutrients: [(HKQuantityTypeIdentifier, String, HKUnit, String)] = [
        (.dietaryEnergyConsumed, "kcal", .kilocalorie(), "kcal"),
        (.dietaryProtein, "protein", .gram(), "protein_g"),
        (.dietaryFatTotal, "fat", .gram(), "fat_g"),
        (.dietaryCarbohydrates, "carbs", .gram(), "carbs_g"),
        (.dietaryFiber, "fiber", .gram(), "fiber_g"),
    ]

    static func shareTypes(_ scope: String) throws -> [HKSampleType] {
        switch scope {
        case "nutrition": return nutrients.map { HKQuantityType($0.0) }
        case "water": return [HKQuantityType(.dietaryWater)]
        default: throw BridgeError.invalidArgs(L10n.tr("Неизвестный тип записи в Здоровье: \(scope)", "Unknown kind of Health write: \(scope)"))
        }
    }

    static func readTypes(_ scope: String) throws -> [HKObjectType] {
        switch scope {
        case "weight": return [HKQuantityType(.bodyMass)]
        case "workouts":
            return [HKObjectType.workoutType(), HKQuantityType(.activeEnergyBurned)] + distanceTypes.map { HKQuantityType($0) }
        case "steps": return [HKQuantityType(.stepCount)]
        case "active_energy": return [HKQuantityType(.activeEnergyBurned)]
        default: throw BridgeError.invalidArgs(L10n.tr("Неизвестный тип чтения из Здоровья: \(scope)", "Unknown kind of Health read: \(scope)"))
        }
    }

    static let distanceTypes: [HKQuantityTypeIdentifier] = [
        .distanceWalkingRunning, .distanceCycling, .distanceSwimming, .distanceWheelchair, .distanceDownhillSnowSports,
    ]

    /// Every type the app ever asks for, for `requested` in health.status.
    static func allTypes() -> (share: Set<HKSampleType>, read: Set<HKObjectType>) {
        let share = Set((try? shareTypes("nutrition")) ?? []).union((try? shareTypes("water")) ?? [])
        var read = Set<HKObjectType>()
        for scope in ["weight", "workouts", "steps", "active_energy"] {
            read.formUnion((try? readTypes(scope)) ?? [])
        }
        return (share, read)
    }

    static func available() throws {
        guard HKHealthStore.isHealthDataAvailable() else {
            throw BridgeError.unavailable(L10n.tr("Приложение «Здоровье» недоступно на этом устройстве", "The Health app isn't available on this device"))
        }
    }

    // MARK: status and authorization

    static func status() async -> JSONObject {
        guard HKHealthStore.isHealthDataAvailable() else {
            return ["available": false, "needs_install": false, "requested": false]
        }
        let types = allTypes()
        let requested: Bool
        do {
            requested = try await store.statusForAuthorizationRequest(toShare: types.share, read: types.read) == .unnecessary
        } catch {
            Log.bridge.error("health.status: \(error.localizedDescription, privacy: .public)")
            requested = false
        }
        return ["available": true, "needs_install": false, "requested": requested]
    }

    static func request(_ args: Args) async throws -> JSONObject {
        try available()
        let write = (args.raw["write"] == nil) ? [] : try args.strings("write")
        let read = (args.raw["read"] == nil) ? [] : try args.strings("read")
        var share = Set<HKSampleType>()
        for scope in write { share.formUnion(try shareTypes(scope)) }
        var readSet = Set<HKObjectType>()
        for scope in read { readSet.formUnion(try readTypes(scope)) }
        guard !share.isEmpty || !readSet.isEmpty else { throw BridgeError.invalidArgs(L10n.tr("Нечего запрашивать", "Nothing to request")) }
        do {
            try await store.requestAuthorization(toShare: share, read: readSet)
        } catch {
            throw map(error)
        }
        let granted = write.filter { scope in
            ((try? shareTypes(scope)) ?? []).allSatisfy { store.authorizationStatus(for: $0) == .sharingAuthorized }
        }
        // HealthKit never says whether reading was allowed: the requested list is all one can report.
        return ["granted_write": granted, "granted_read": read]
    }

    // MARK: writes

    static func writeMeals(_ args: Args) async throws -> JSONObject {
        try available()
        let meals = try args.objects("meals")
        guard !meals.isEmpty else { return ["written": 0] }
        var correlations: [HKObject] = []
        var stale: [HKQuantityTypeIdentifier: [String]] = [:]
        for meal in meals {
            let built = try correlation(meal)
            correlations.append(built.correlation)
            for (type, id) in built.absent { stale[type, default: []].append(id) }
        }
        do {
            try await store.save(correlations)
        } catch {
            throw map(error)
        }
        // A nutrient that went to zero is left out of the new version; remove its old sample, if any.
        for (type, ids) in stale {
            _ = try? await deleteSamples(of: HKQuantityType(type), syncIDs: ids)
        }
        return ["written": correlations.count]
    }

    private static func correlation(_ meal: Args) throws -> (correlation: HKCorrelation, absent: [(HKQuantityTypeIdentifier, String)]) {
        let syncID = try meal.string("sync_id")
        guard !syncID.isEmpty else { throw BridgeError.invalidArgs(L10n.tr("Пустой sync_id", "Empty sync_id")) }
        let version = NSNumber(value: try meal.int64("version"))
        let at = Date(ms: try meal.int64("at_ms"))
        let name = meal.optionalString("name") ?? ""
        var samples = Set<HKSample>()
        var absent: [(HKQuantityTypeIdentifier, String)] = []
        for (type, suffix, unit, field) in nutrients {
            let value = max(0, try meal.double(field, default: 0))
            let id = "\(syncID):\(suffix)"
            // A food correlation always holds its energy, even 0 kcal (water with lemon); other nutrients only
            // when present, so Health is not filled with "0 g" rows.
            guard value > 0 || type == .dietaryEnergyConsumed else {
                absent.append((type, id))
                continue
            }
            var metadata: [String: Any] = [HKMetadataKeySyncIdentifier: id, HKMetadataKeySyncVersion: version]
            if !name.isEmpty { metadata[HKMetadataKeyFoodType] = name }
            samples.insert(HKQuantitySample(
                type: HKQuantityType(type), quantity: HKQuantity(unit: unit, doubleValue: value), start: at, end: at, metadata: metadata
            ))
        }
        var metadata: [String: Any] = [
            HKMetadataKeySyncIdentifier: syncID,
            HKMetadataKeySyncVersion: version,
            "HvatitMealType": meal.optionalString("meal_type") ?? "unknown",
        ]
        if !name.isEmpty { metadata[HKMetadataKeyFoodType] = name }
        let correlation = HKCorrelation(type: HKCorrelationType(.food), start: at, end: at, objects: samples, metadata: metadata)
        return (correlation, absent)
    }

    static func writeWater(_ args: Args) async throws -> JSONObject {
        try available()
        let items = try args.objects("items")
        guard !items.isEmpty else { return ["written": 0] }
        let samples: [HKObject] = try items.map { item in
            let syncID = try item.string("sync_id")
            let ml = try item.double("ml")
            guard ml > 0 else { throw BridgeError.invalidArgs(L10n.tr("Объём воды должен быть больше нуля", "The amount of water must be above zero")) }
            let at = Date(ms: try item.int64("at_ms"))
            let metadata: [String: Any] = [
                HKMetadataKeySyncIdentifier: syncID,
                HKMetadataKeySyncVersion: NSNumber(value: try item.int64("version")),
            ]
            return HKQuantitySample(
                type: HKQuantityType(.dietaryWater), quantity: HKQuantity(unit: .literUnit(with: .milli), doubleValue: ml),
                start: at, end: at, metadata: metadata
            )
        }
        do {
            try await store.save(samples)
        } catch {
            throw map(error)
        }
        return ["written": samples.count]
    }

    // MARK: deletes

    static func deleteMeals(_ args: Args) async throws -> JSONObject {
        try available()
        let ids = try args.strings("sync_ids")
        guard !ids.isEmpty else { return ["deleted": 0] }
        let deleted = try await deleteSamples(of: HKCorrelationType(.food), syncIDs: ids)
        // Deleting a correlation is not documented to delete its samples: remove them by their own ids.
        for (type, suffix, _, _) in nutrients {
            _ = try await deleteSamples(of: HKQuantityType(type), syncIDs: ids.map { "\($0):\(suffix)" })
        }
        return ["deleted": deleted]
    }

    static func deleteWater(_ args: Args) async throws -> JSONObject {
        try available()
        let ids = try args.strings("sync_ids")
        guard !ids.isEmpty else { return ["deleted": 0] }
        return ["deleted": try await deleteSamples(of: HKQuantityType(.dietaryWater), syncIDs: ids)]
    }

    private static func deleteSamples(of type: HKObjectType, syncIDs: [String]) async throws -> Int {
        let predicate = HKQuery.predicateForObjects(withMetadataKey: HKMetadataKeySyncIdentifier, allowedValues: syncIDs)
        do {
            return try await store.deleteObjects(of: type, predicate: predicate)
        } catch let error as HKError where error.code == .errorNoData {
            return 0
        } catch {
            throw map(error)
        }
    }

    // MARK: reads

    /// Samples since `since`, not written by this app.
    private static func othersSince(_ since: Date) -> NSPredicate {
        NSCompoundPredicate(andPredicateWithSubpredicates: [
            HKQuery.predicateForSamples(withStart: since, end: nil, options: .strictStartDate),
            NSCompoundPredicate(notPredicateWithSubpredicate: HKQuery.predicateForObjects(from: HKSource.default())),
        ])
    }

    static func readWeights(_ args: Args) async throws -> JSONObject {
        try available()
        let since = Date(ms: try args.int64("since_ms", default: 0))
        let query = HKSampleQueryDescriptor(
            predicates: [.quantitySample(type: HKQuantityType(.bodyMass), predicate: othersSince(since))],
            sortDescriptors: [SortDescriptor(\.startDate, order: .forward)],
            limit: 1000
        )
        let samples: [HKQuantitySample]
        do {
            samples = try await query.result(for: store)
        } catch {
            throw map(error)
        }
        let kg = HKUnit.gramUnit(with: .kilo)
        return ["samples": samples.map { s in
            ["id": s.uuid.uuidString, "at_ms": s.startDate.ms, "kg": (s.quantity.doubleValue(for: kg) * 100).rounded() / 100] as JSONObject
        }]
    }

    static func readWorkouts(_ args: Args) async throws -> JSONObject {
        try available()
        let since = Date(ms: try args.int64("since_ms", default: 0))
        let query = HKSampleQueryDescriptor(
            predicates: [.workout(othersSince(since))],
            sortDescriptors: [SortDescriptor(\.startDate, order: .forward)],
            limit: 500
        )
        let workouts: [HKWorkout]
        do {
            workouts = try await query.result(for: store)
        } catch {
            throw map(error)
        }
        return ["workouts": workouts.map(describe)]
    }

    private static func describe(_ workout: HKWorkout) -> JSONObject {
        let energy = workout.statistics(for: HKQuantityType(.activeEnergyBurned))?.sumQuantity()?.doubleValue(for: .kilocalorie()) ?? 0
        var km = 0.0
        for type in distanceTypes {
            if let meters = workout.statistics(for: HKQuantityType(type))?.sumQuantity()?.doubleValue(for: .meter()) {
                km = max(km, meters / 1000)
            }
        }
        let title = (workout.metadata?[HKMetadataKeyWorkoutBrandName] as? String) ?? ""
        return [
            "id": workout.uuid.uuidString,
            "start_ms": workout.startDate.ms,
            "end_ms": workout.endDate.ms,
            "type": WorkoutNames.name(workout.workoutActivityType),
            "title": title,
            "active_kcal": (energy * 10).rounded() / 10,
            "distance_km": (km * 100).rounded() / 100,
        ]
    }

    static func readDaily(_ args: Args) async throws -> JSONObject {
        try available()
        let days = min(max(try args.int("days", default: 7), 1), 90)
        let calendar = Calendar.current
        let today = calendar.startOfDay(for: Date())
        guard let start = calendar.date(byAdding: .day, value: -(days - 1), to: today) else {
            throw BridgeError.invalidArgs(L10n.tr("Неверное число дней", "Invalid number of days"))
        }
        let steps = try await dailySums(.stepCount, unit: .count(), from: start, anchor: today)
        let energy = try await dailySums(.activeEnergyBurned, unit: .kilocalorie(), from: start, anchor: today)
        let formatter = DateFormatter()
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = calendar.timeZone
        formatter.dateFormat = "yyyy-MM-dd"
        var out: [JSONObject] = []
        for offset in 0..<days {
            guard let day = calendar.date(byAdding: .day, value: offset, to: start) else { continue }
            out.append([
                "date": formatter.string(from: day),
                "steps": Int((steps[day] ?? 0).rounded()),
                "active_kcal": Int((energy[day] ?? 0).rounded()),
            ])
        }
        return ["days": out]
    }

    /// Sum per local day, keyed by the day's start.
    private static func dailySums(_ id: HKQuantityTypeIdentifier, unit: HKUnit, from start: Date, anchor: Date) async throws -> [Date: Double] {
        let query = HKStatisticsCollectionQueryDescriptor(
            predicate: .quantitySample(type: HKQuantityType(id), predicate: othersSince(start)),
            options: .cumulativeSum,
            anchorDate: anchor,
            intervalComponents: DateComponents(day: 1)
        )
        let collection: HKStatisticsCollection
        do {
            collection = try await query.result(for: store)
        } catch {
            throw map(error)
        }
        var sums: [Date: Double] = [:]
        collection.enumerateStatistics(from: start, to: Date()) { statistics, _ in
            sums[statistics.startDate] = statistics.sumQuantity()?.doubleValue(for: unit) ?? 0
        }
        return sums
    }

    @MainActor
    static func open() async throws -> JSONObject {
        if let health = URL(string: "x-apple-health://"), await UIApplication.shared.open(health) {
            return [:]
        }
        // No Health app (iPad without it): the app's own settings page has the Health switches.
        if let settings = URL(string: UIApplication.openSettingsURLString), await UIApplication.shared.open(settings) {
            return [:]
        }
        throw BridgeError.unavailable(L10n.tr("Не удалось открыть «Здоровье»", "Couldn't open Health"))
    }

    // MARK: errors

    static func map(_ error: Error) -> Error {
        guard let error = error as? HKError else { return error }
        switch error.code {
        case .errorHealthDataUnavailable:
            return BridgeError.unavailable(L10n.tr("«Здоровье» недоступно на этом устройстве", "Health isn't available on this device"))
        case .errorHealthDataRestricted:
            return BridgeError.denied(L10n.tr("«Здоровье» запрещено ограничениями устройства", "Health is blocked by the device's restrictions"))
        case .errorAuthorizationDenied, .errorAuthorizationNotDetermined, .errorRequiredAuthorizationDenied:
            return BridgeError.denied(L10n.tr("Нет доступа к «Здоровью»: его можно включить в настройках", "No access to Health: you can turn it on in Settings"))
        case .errorDatabaseInaccessible:
            return BridgeError.unavailable(L10n.tr("Данные «Здоровья» закрыты, пока телефон заблокирован", "Health data is locked while the phone is locked"))
        case .errorInvalidArgument:
            return BridgeError.invalidArgs(error.localizedDescription)
        case .errorUserCanceled:
            return BridgeError.cancelled(L10n.tr("Запрос доступа к «Здоровью» отменён", "The Health access request was cancelled"))
        case .errorNoData:
            return BridgeError.notFound(L10n.tr("Нет данных", "No data"))
        default:
            return BridgeError.internal("HealthKit: \(error.localizedDescription) (\(error.code.rawValue))")
        }
    }
}

/// Workout types as the server receives them (`HealthWorkout.activity_type`: "running", "walking", …).
enum WorkoutNames {
    static func name(_ type: HKWorkoutActivityType) -> String {
        // `.dance` (52) is deprecated since iOS 14; workouts recorded before still carry it.
        if type.rawValue == 52 { return "dance" }
        switch type {
        case .running: return "running"
        case .walking: return "walking"
        case .hiking: return "hiking"
        case .cycling: return "cycling"
        case .handCycling: return "hand_cycling"
        case .swimming: return "swimming"
        case .elliptical: return "elliptical"
        case .stairs, .stairClimbing, .stepTraining: return "stairs"
        case .rowing: return "rowing"
        case .traditionalStrengthTraining: return "strength"
        case .functionalStrengthTraining: return "functional_strength"
        case .coreTraining: return "core_training"
        case .highIntensityIntervalTraining: return "hiit"
        case .crossTraining: return "cross_training"
        case .mixedCardio: return "mixed_cardio"
        case .yoga: return "yoga"
        case .pilates: return "pilates"
        case .cardioDance, .socialDance: return "dance"
        case .flexibility: return "flexibility"
        case .cooldown: return "cooldown"
        case .jumpRope: return "jump_rope"
        case .kickboxing, .boxing: return "boxing"
        case .martialArts: return "martial_arts"
        case .tennis: return "tennis"
        case .tableTennis: return "table_tennis"
        case .badminton: return "badminton"
        case .soccer: return "soccer"
        case .basketball: return "basketball"
        case .volleyball: return "volleyball"
        case .hockey: return "hockey"
        case .downhillSkiing: return "downhill_skiing"
        case .crossCountrySkiing: return "cross_country_skiing"
        case .snowboarding: return "snowboarding"
        case .skatingSports: return "skating"
        case .climbing: return "climbing"
        case .wheelchairWalkPace, .wheelchairRunPace: return "wheelchair"
        case .golf: return "golf"
        case .paddleSports: return "paddling"
        case .surfingSports: return "surfing"
        case .waterFitness: return "water_fitness"
        case .other: return "other"
        default: return "hk_\(type.rawValue)"
        }
    }
}
