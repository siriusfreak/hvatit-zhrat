// audio.* — voice input: AAC in an .m4a file (the server transcribes it with whisper), with metering for the
// level indicator. One recording at a time; all recorder state lives on one serial queue.

import AVFoundation

enum AudioOps {
    static func register(_ table: inout [String: Bridge.Handler]) {
        table["audio.start"] = { _ in try await Recorder.shared.start() }
        table["audio.stop"] = { _ in try await Recorder.shared.stop() }
        table["audio.cancel"] = { _ in try await Recorder.shared.cancel() }
        table["audio.level"] = { _ in try await Recorder.shared.level() }
    }
}

final class Recorder {
    static let shared = Recorder()

    private let queue = DispatchQueue(label: "ru.siriusfrk.hvatit.audio")
    private var recorder: AVAudioRecorder?

    /// Runs `body` on the recorder's queue and answers within `timeout` even if the audio stack hangs (in the
    /// iOS 27.3 simulator `AVAudioRecorder.record()` never returns when the Mac gives it no microphone): the
    /// caller gets `unavailable`, the queue finishes whenever the system lets it.
    private func onQueue<T>(timeout: TimeInterval, once: Once = Once(), _ body: @escaping () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                let result = Result { try body() }
                if once.claim() { continuation.resume(with: result) }
            }
            DispatchQueue.global(qos: .userInitiated).asyncAfter(deadline: .now() + timeout) {
                if once.claim() {
                    Log.bridge.error("audio: no answer from the audio system in \(timeout, privacy: .public) s")
                    continuation.resume(throwing: BridgeError.unavailable(L10n.tr("Микрофон не отвечает: попробуйте ещё раз", "The microphone isn't responding: try again")))
                }
            }
        }
    }

    /// The first of several racing paths wins.
    final class Once: @unchecked Sendable {
        private let lock = NSLock()
        private var done = false

        func claim() -> Bool {
            lock.lock()
            defer { lock.unlock() }
            if done { return false }
            done = true
            return true
        }

        /// The caller already has its answer (the watchdog won).
        var isDone: Bool {
            lock.lock()
            defer { lock.unlock() }
            return done
        }
    }

    func start() async throws -> JSONObject {
        switch AVAudioApplication.shared.recordPermission {
        case .granted: break
        case .undetermined:
            guard await AVAudioApplication.requestRecordPermission() else { throw BridgeError.denied(L10n.tr("Нет доступа к микрофону", "No access to the microphone")) }
        case .denied: throw BridgeError.denied(L10n.tr("Нет доступа к микрофону: его можно включить в настройках", "No access to the microphone: you can turn it on in Settings"))
        @unknown default: throw BridgeError.denied(L10n.tr("Нет доступа к микрофону", "No access to the microphone"))
        }
        let url = try AppPaths.cache("audio").appendingPathComponent(UUID().uuidString.lowercased()).appendingPathExtension("m4a")
        let once = Once()
        return try await onQueue(timeout: 8, once: once) {
            self.discard()
            let session = AVAudioSession.sharedInstance()
            do {
                try session.setCategory(.playAndRecord, mode: .default, options: [.defaultToSpeaker])
                try session.setActive(true)
            } catch {
                throw BridgeError.unavailable(L10n.tr("Микрофон занят: \(error.localizedDescription)", "The microphone is busy: \(error.localizedDescription)"))
            }
            let settings: [String: Any] = [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: 22_050,
                AVNumberOfChannelsKey: 1,
                AVEncoderAudioQualityKey: AVAudioQuality.high.rawValue,
            ]
            let recorder: AVAudioRecorder
            do {
                recorder = try AVAudioRecorder(url: url, settings: settings)
            } catch {
                try? session.setActive(false, options: .notifyOthersOnDeactivation)
                throw BridgeError.internal(L10n.tr("Не удалось начать запись: \(error.localizedDescription)", "Couldn't start recording: \(error.localizedDescription)"))
            }
            recorder.isMeteringEnabled = true
            guard recorder.record() else {
                try? session.setActive(false, options: .notifyOthersOnDeactivation)
                throw BridgeError.unavailable(L10n.tr("Запись не началась: микрофон занят другим приложением?", "Recording didn't start: is another app using the microphone?"))
            }
            if once.isDone {
                // The watchdog already answered `unavailable`: nobody will stop this recording.
                recorder.stop()
                recorder.deleteRecording()
                self.deactivate()
                throw BridgeError.cancelled()
            }
            self.recorder = recorder
            return [:]
        }
    }

    func stop() async throws -> JSONObject {
        try await onQueue(timeout: 5) {
            guard let recorder = self.recorder else { throw BridgeError.notFound(L10n.tr("Запись не идёт", "Not recording")) }
            let duration = recorder.currentTime
            recorder.stop()
            self.recorder = nil
            self.deactivate()
            return ["path": recorder.url.path, "mime": "audio/mp4", "duration_ms": Int64((duration * 1000).rounded())]
        }
    }

    func cancel() async throws -> JSONObject {
        try await onQueue(timeout: 5) {
            self.discard()
            return [:]
        }
    }

    func level() async throws -> JSONObject {
        try await onQueue(timeout: 2) {
            guard let recorder = self.recorder, recorder.isRecording else { return ["level": 0.0] }
            recorder.updateMeters()
            // dBFS → 0…1 over the range where speech lives (−50 dB is silence in a room).
            let db = Double(recorder.averagePower(forChannel: 0))
            return ["level": min(1, max(0, (db + 50) / 50))]
        }
    }

    /// On the queue: stops and deletes a recording in progress.
    private func discard() {
        guard let recorder else { return }
        recorder.stop()
        recorder.deleteRecording()
        self.recorder = nil
        deactivate()
    }

    private func deactivate() {
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }
}
