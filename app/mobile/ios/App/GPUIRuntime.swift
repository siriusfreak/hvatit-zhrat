// gpui in the scene's window (gpui-mobile embedded mode): one gpui window per process, its view controller a
// child of HostViewController, frames from a CADisplayLink that pauses when gpui has nothing to draw and is
// resumed by gpui's frame waker (the logic of gpui-mobile's example/ios/main.m).

import QuartzCore
import UIKit

@MainActor
final class GPUIRuntime {
    static let shared = GPUIRuntime()

    private(set) var window: UnsafeMutableRawPointer?
    private var controller: UIViewController?
    private var link: CADisplayLink?

    /// Starts gpui on the first call (hz_ios_register_app opens the main window); later scenes get the same
    /// controller back.
    func start() -> UIViewController? {
        if let controller { return controller }
        hz_ios_register_app()
        guard let window = gpui_ios_get_window(), let pointer = gpui_ios_view_controller(window) else {
            Log.app.fault("gpui did not open its window: see the rust log above")
            return nil
        }
        self.window = window
        let controller = Unmanaged<UIViewController>.fromOpaque(pointer).takeUnretainedValue()
        self.controller = controller
        // The context is this singleton, alive for the whole process.
        gpui_ios_set_frame_waker(window, { context in
            guard let context else { return }
            let runtime = Unmanaged<GPUIRuntime>.fromOpaque(context).takeUnretainedValue()
            MainActor.assumeIsolated { runtime.wake() }
        }, Unmanaged.passUnretained(self).toOpaque())
        ReturnKey.install()
        resumeFrames()
        return controller
    }

    func resumeFrames() {
        guard window != nil else { return }
        if link == nil {
            let link = CADisplayLink(target: DisplayLinkTarget.shared, selector: #selector(DisplayLinkTarget.tick))
            link.add(to: .main, forMode: .common)
            self.link = link
        }
        link?.isPaused = false
    }

    func stopFrames() {
        link?.invalidate()
        link = nil
    }

    fileprivate func tick() {
        guard let window else { return }
        if !gpui_ios_request_frame(window) {
            // Idle: no CPU until gpui asks again through the waker.
            link?.isPaused = true
        }
    }

    private func wake() {
        link?.isPaused = false
    }

    /// The host resized the gpui view: publish the new geometry and a frame drawn at it in one transaction, or
    /// Core Animation stretches the previous drawable until the next tick.
    func layout() {
        guard let window else { return }
        gpui_ios_layout_view(window)
        _ = gpui_ios_request_frame(window)
    }
}

/// CADisplayLink retains its target; a separate object keeps that retain away from the runtime.
private final class DisplayLinkTarget: NSObject {
    static let shared = DisplayLinkTarget()

    @objc func tick() {
        MainActor.assumeIsolated { GPUIRuntime.shared.tick() }
    }
}

/// The root view controller: gpui's view from the top edge of the screen to the bottom one, as the design draws the
/// pages (a photo under the clock, the tab bar's enamel down to the edge). What the status bar, the home indicator
/// and the keyboard cover goes to Rust as insets (hz_ios_insets), as on Android; so do the dark theme and «Reduce
/// Motion» (hz_ios_system), which gpui-mobile does not follow on iOS.
final class HostViewController: UIViewController {
    private let container = GPUIContainerView()
    private let keyboardEdge = UIView()

    override func loadView() {
        let view = UIView()
        view.backgroundColor = Chrome.shared.background
        self.view = view
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        container.translatesAutoresizingMaskIntoConstraints = false
        container.clipsToBounds = true
        view.addSubview(container)
        let guide = view.safeAreaLayoutGuide
        // Its layout follows the keyboard, and with it viewDidLayoutSubviews.
        keyboardEdge.isHidden = true
        keyboardEdge.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(keyboardEdge)
        NSLayoutConstraint.activate([
            container.topAnchor.constraint(equalTo: view.topAnchor),
            container.leadingAnchor.constraint(equalTo: guide.leadingAnchor),
            container.trailingAnchor.constraint(equalTo: guide.trailingAnchor),
            container.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            keyboardEdge.heightAnchor.constraint(equalToConstant: 0),
            keyboardEdge.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            keyboardEdge.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            // The keyboard layout guide sits on the bottom safe area while the keyboard is hidden.
            keyboardEdge.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        Chrome.shared.host = self
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (host: HostViewController, _) in
            host.reportSystem()
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(reportSystem),
            name: UIAccessibility.reduceMotionStatusDidChangeNotification, object: nil)
        reportSystem()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        reportInsets()
    }

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        reportInsets()
    }

    /// Rust keeps the last value and takes it on its own turn: UIKit lays out also in the middle of a gpui update.
    /// gpui then asks for the frame itself (its waker), never in the background, where the traits flip for snapshots.
    private func reportInsets() {
        guard view.bounds.height > 0 else { return }
        let scale = view.traitCollection.displayScale
        let top = view.safeAreaInsets.top
        let bottom = max(view.safeAreaInsets.bottom, view.bounds.maxY - keyboardEdge.frame.maxY)
        hz_ios_insets(Int32((top * scale).rounded()), Int32((bottom * scale).rounded()))
    }

    @objc private func reportSystem() {
        hz_ios_system(traitCollection.userInterfaceStyle == .dark, UIAccessibility.isReduceMotionEnabled)
    }

    /// Adopts gpui's controller (also from a previous, disconnected scene).
    func embed(_ child: UIViewController) {
        if child.parent != nil {
            child.willMove(toParent: nil)
            child.view.removeFromSuperview()
            child.removeFromParent()
        }
        addChild(child)
        container.content = child.view
        child.didMove(toParent: self)
    }

    override var preferredStatusBarStyle: UIStatusBarStyle { Chrome.shared.statusBarStyle }

    /// Where gpui's view is in the window, in points (the e2e marks are relative to it).
    var gpuiFrameInWindow: CGRect { container.convert(container.bounds, to: nil) }
}

final class GPUIContainerView: UIView {
    var content: UIView? {
        didSet {
            oldValue?.removeFromSuperview()
            if let content {
                content.autoresizingMask = []
                addSubview(content)
                setNeedsLayout()
            }
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let content, bounds.width > 0, bounds.height > 0, content.frame != bounds else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        content.frame = bounds
        MainActor.assumeIsolated { GPUIRuntime.shared.layout() }
        CATransaction.commit()
    }
}

/// The colour under gpui's view, and the glyphs of the status bar over it.
@MainActor
final class Chrome {
    static let shared = Chrome()

    /// The launch screen's colour until the gpui theme reports its own.
    private(set) var background: UIColor = UIColor(named: "LaunchBackground") ?? .systemBackground
    private(set) var statusBarStyle: UIStatusBarStyle = .default
    weak var host: UIViewController? {
        didSet { apply() }
    }

    func set(rgb: UInt32) {
        let r = CGFloat((rgb >> 16) & 0xFF) / 255, g = CGFloat((rgb >> 8) & 0xFF) / 255, b = CGFloat(rgb & 0xFF) / 255
        background = UIColor(red: r, green: g, blue: b, alpha: 1)
        apply()
    }

    /// `app.status_bar`: light glyphs over a photo or a dark page.
    func set(lightGlyphs: Bool) {
        statusBarStyle = lightGlyphs ? .lightContent : .darkContent
        apply()
    }

    private func apply() {
        guard let host else { return }
        host.view.backgroundColor = background
        host.view.window?.backgroundColor = background
        host.setNeedsStatusBarAppearanceUpdate()
    }
}

/// `void hz_ios_set_chrome(uint32_t rgb)`: Rust, on the main thread, whenever the gpui theme changes.
@_cdecl("hz_ios_set_chrome")
public func hzIosSetChrome(_ rgb: UInt32) {
    if Thread.isMainThread {
        MainActor.assumeIsolated { Chrome.shared.set(rgb: rgb) }
    } else {
        DispatchQueue.main.async { Chrome.shared.set(rgb: rgb) }
    }
}

/// Return of the software keyboard in a field of one line. gpui-mobile's hidden text view (GPUITextInputView) passes
/// it on as a line break, which such a field drops: nothing happened. Its `insertText:` asks Rust first; a text area,
/// and a word still being composed, get what they got before.
@MainActor
enum ReturnKey {
    private static var installed = false

    /// After gpui made its window: the class is registered with it.
    static func install() {
        guard !installed else { return }
        let selector = #selector(UIKeyInput.insertText(_:))
        guard let view = NSClassFromString("GPUITextInputView"),
              let method = class_getInstanceMethod(view, selector)
        else {
            Log.app.error("GPUITextInputView is gone from gpui-mobile: Return does nothing in one-line fields")
            return
        }
        installed = true
        typealias Insert = @convention(c) (UITextView, Selector, NSString) -> Void
        let original = unsafeBitCast(method_getImplementation(method), to: Insert.self)
        let insert: @convention(block) (UITextView, NSString) -> Void = { view, text in
            let taken = text.isEqual(to: "\n") && MainActor.assumeIsolated {
                view.markedTextRange == nil && hz_ios_return()
            }
            if !taken { original(view, selector, text) }
        }
        method_setImplementation(method, imp_implementationWithBlock(insert))
    }
}

/// `void hz_ios_reload_keyboard(void)`: Rust, on the main thread, when a field of another layout takes a keyboard that
/// is up. gpui-mobile only sets `keyboardType` of its text view, which UIKit reads when the keyboard comes up.
@_cdecl("hz_ios_reload_keyboard")
public func hzIosReloadKeyboard() {
    MainActor.assumeIsolated {
        _ = UIApplication.shared.sendAction(#selector(UIResponder.reloadInputViews), to: nil, from: nil, for: nil)
    }
}
