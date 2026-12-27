package dev.gpui.mobile;

/**
 * Lifecycle hooks gpui-mobile's event loop calls on every pause, resume and exit
 * (android/jni.rs: pause_platform_views, resume_platform_views, dispose_all_platform_views).
 *
 * The real class hosts native views (camera preview, web view, video) composited under the GPUI surface and pulls
 * in GpuiCamera and GpuiVideoPlayer. «Хватит жрать» uses none of them, so these are no-ops: without the class the
 * loop logs a ClassNotFoundException stack trace on every pause and resume.
 */
public final class GpuiPlatformView {
    private GpuiPlatformView() {}

    public static void pauseAll() {}

    public static void resumeAll() {}

    public static void disposeAll() {}
}
