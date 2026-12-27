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

/// The root view controller: gpui's view inside the safe area, above the keyboard (so a focused field is never
/// under it), on the page colour that Rust sets from the gpui theme.
final class HostViewController: UIViewController {
    private let container = GPUIContainerView()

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
        NSLayoutConstraint.activate([
            container.topAnchor.constraint(equalTo: guide.topAnchor),
            container.leadingAnchor.constraint(equalTo: guide.leadingAnchor),
            container.trailingAnchor.constraint(equalTo: guide.trailingAnchor),
            // The keyboard layout guide sits on the bottom safe area while the keyboard is hidden.
            container.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        Chrome.shared.host = self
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

/// The colour around gpui's view (status bar, home indicator, the edge above the keyboard).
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
        // Relative luminance (sRGB weights): light text on dark pages.
        statusBarStyle = (0.2126 * r + 0.7152 * g + 0.0722 * b) < 0.5 ? .lightContent : .darkContent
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
