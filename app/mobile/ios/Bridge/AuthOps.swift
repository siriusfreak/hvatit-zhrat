// auth.start — the Keycloak page in ASWebAuthenticationSession (App Review rejects logins that bounce to Safari;
// gpui-mobile's url_launcher uses the dead one-argument openURL: and opens nothing on iOS 18+).

import AuthenticationServices
import UIKit

enum AuthOps {
    static func register(_ table: inout [String: Bridge.Handler]) {
        table["auth.start"] = { args in try await start(args) }
    }

    static func start(_ args: Args) async throws -> JSONObject {
        let text = try args.string("url")
        guard let url = URL(string: text), let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http" else {
            throw BridgeError.invalidArgs(L10n.tr("Неверный адрес входа: \(text)", "Invalid sign-in address: \(text)"))
        }
        let callback = args.optionalString("callback_scheme") ?? "ru.siriusfrk.hvatit"
        guard !callback.isEmpty, !callback.contains(":") else {
            throw BridgeError.invalidArgs(L10n.tr("Неверная схема возврата: \(callback)", "Invalid return scheme: \(callback)"))
        }
        let redirect = try await AuthSession.shared.run(url: url, callbackScheme: callback, ephemeral: args.bool("ephemeral", default: false))
        return ["redirect_url": redirect.absoluteString]
    }
}

/// One login at a time; a new auth.start cancels the previous one (the person tapped «Войти» again).
@MainActor
final class AuthSession: NSObject, ASWebAuthenticationPresentationContextProviding {
    static let shared = AuthSession()

    /// How long a cancelled or just closed login sheet may take to leave the screen before the next one is
    /// presented anyway.
    static let dismissTimeout: TimeInterval = 3
    /// An ephemeral session whose page is not on screen after this never shows it: UIKit refused to present it,
    /// and the call answers `unavailable` instead of waiting for a sheet that will not come.
    static let presentTimeout: TimeInterval = 8

    /// What became of an OAuth redirect that arrived through the scene (SceneDelegate, DeepLinks).
    enum Delivery {
        /// It completed the pending login.
        case delivered
        /// A login is pending, but the redirect carries another `state` (another app opened the callback).
        case foreign
        /// No login is waiting: Rust redeems it with the persisted one (`auth_redirect`).
        case nobodyWaits
    }

    private var session: ASWebAuthenticationSession?
    private var continuation: CheckedContinuation<URL, Error>?
    private var scheme = ""
    /// The `state` of the pending login's URL: a redirect must carry the same one to complete it.
    private var state: String?
    /// Controllers presented in the key window when the pending session started: its sheet goes on top.
    private var depth = 0
    /// Which run a completion handler or watchdog belongs to: late answers of a replaced session are dropped.
    private var generation = 0

    var isPending: Bool { continuation != nil }

    func run(url: URL, callbackScheme: String, ephemeral: Bool) async throws -> URL {
        generation += 1
        let mine = generation
        let replaced = continuation != nil
        let previousDepth = depth
        finish(.failure(BridgeError.cancelled(L10n.tr("Начат новый вход", "A new sign-in has started"))))
        // The cancelled (or just closed) sheet animates away for a moment, and UIKit refuses to present from a
        // controller that is being dismissed: the new session would neither appear nor ever answer.
        let settled = await Presenter.settle(depth: replaced ? previousDepth : Int.max, timeout: Self.dismissTimeout)
        guard generation == mine else { throw BridgeError.cancelled(L10n.tr("Начат новый вход", "A new sign-in has started")) }
        if !settled {
            Log.bridge.warning("auth.start: the previous login sheet is still on screen, presenting anyway")
        }
        return try await withCheckedThrowingContinuation { continuation in
            self.continuation = continuation
            self.scheme = callbackScheme.lowercased()
            self.state = Self.state(of: url)
            self.depth = Presenter.presented().count
            let completion: ASWebAuthenticationSession.CompletionHandler = { [weak self] url, error in
                // Called on the main queue; hop explicitly anyway (the header does not promise it).
                DispatchQueue.main.async {
                    guard let self, self.generation == mine else { return }
                    if let url {
                        self.finish(.success(url))
                    } else {
                        self.finish(.failure(Self.map(error)))
                    }
                }
            }
            let session: ASWebAuthenticationSession
            if #available(iOS 17.4, *) {
                session = ASWebAuthenticationSession(url: url, callback: .customScheme(callbackScheme), completionHandler: completion)
            } else {
                session = ASWebAuthenticationSession(url: url, callbackURLScheme: callbackScheme, completionHandler: completion)
            }
            session.presentationContextProvider = self
            session.prefersEphemeralWebBrowserSession = ephemeral
            self.session = session
            if !session.start() {
                finish(.failure(BridgeError.unavailable(L10n.tr("Не удалось открыть страницу входа", "Couldn't open the sign-in page"))))
                return
            }
            // A shared-cookie session first asks «“Hvatit” Wants to Use … to Sign In» in another process: the app's
            // windows show nothing and it stays active, so nothing here can tell that prompt from a presentation
            // that failed. Its own sheet comes only after «Continue», long after a replaced sheet has gone.
            if ephemeral {
                watch(generation: mine)
            }
        }
    }

    /// Until the page is up: a new controller in the key window, or the app no longer active (the person left:
    /// from then on they decide).
    private func watch(generation mine: Int) {
        let end = Date().addingTimeInterval(Self.presentTimeout)
        Task { @MainActor [weak self] in
            while Date() < end {
                try? await Task.sleep(nanoseconds: 100_000_000)
                guard let self, self.generation == mine, self.continuation != nil else { return }
                if Presenter.presented().count > self.depth || UIApplication.shared.applicationState != .active {
                    return
                }
            }
            guard let self, self.generation == mine, self.continuation != nil else { return }
            Log.bridge.error("auth.start: the login page did not appear in \(Self.presentTimeout, privacy: .public) s")
            self.finish(.failure(BridgeError.unavailable(L10n.tr("Страница входа не открылась — попробуйте ещё раз", "The sign-in page didn't open — try again"))))
        }
    }

    /// A redirect that came through scene(_:openURLContexts:) instead (a lost session): it completes the pending
    /// login when it carries that login's `state`, and the sheet it bypassed is closed.
    func deliver(_ url: URL) -> Delivery {
        guard continuation != nil, url.scheme?.lowercased() == scheme else { return .nobodyWaits }
        guard Self.state(of: url) == state else { return .foreign }
        finish(.success(url))
        return .delivered
    }

    /// Resolves the pending call once and closes its sheet if it is still up (cancel does nothing to a session
    /// that has already completed).
    private func finish(_ result: Result<URL, Error>) {
        guard let continuation else { return }
        self.continuation = nil
        let session = self.session
        self.session = nil
        state = nil
        session?.cancel()
        continuation.resume(with: result)
    }

    private static func state(of url: URL) -> String? {
        URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "state" }?.value
    }

    private static func map(_ error: Error?) -> Error {
        guard let error else { return BridgeError.internal(L10n.tr("Вход завершился без адреса возврата", "Sign-in ended without a return address")) }
        let ns = error as NSError
        guard ns.domain == ASWebAuthenticationSessionErrorDomain else { return error }
        switch ASWebAuthenticationSessionError.Code(rawValue: ns.code) {
        case .canceledLogin: return BridgeError.cancelled(L10n.tr("Вход отменён", "Sign-in cancelled"))
        case .presentationContextNotProvided, .presentationContextInvalid:
            return BridgeError.unavailable(L10n.tr("Нет окна для страницы входа", "No window for the sign-in page"))
        default: return error
        }
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        Presenter.keyWindow ?? ASPresentationAnchor()
    }
}
