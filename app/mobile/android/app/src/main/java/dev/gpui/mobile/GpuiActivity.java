package dev.gpui.mobile;

import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.util.Log;

import androidx.core.splashscreen.SplashScreen;

/**
 * gpui-mobile's host Activity (example/android/gradle/.../GpuiActivity.java at rev 7548ebc4b2), trimmed for
 * «Хватит жрать»: the media-session, camera and video helpers are not shipped, so their references are gone.
 *
 * <ul>
 *   <li>Holds the AndroidX splash screen until the Rust side has rendered its first frame
 *       ({@code NATIVE_INITIALIZED} in gpui-mobile's android/jni.rs).</li>
 *   <li>Loads the native library with {@link System#loadLibrary} so JNI resolves the {@code native} methods
 *       (NativeActivity's own dlopen does not register them).</li>
 *   <li>Does not forward deep links to gpui-mobile's deeplink package (the example's {@code nativeOnDeepLink}):
 *       the app does not use it, and its native side logs every URL in full, Telegram import keys included. The
 *       app routes links, shares and notification taps itself in {@code ru.siriusfrk.hvatit.MainActivity}.</li>
 * </ul>
 *
 * The package name is fixed: gpui-mobile's Rust code exports {@code Java_dev_gpui_mobile_GpuiActivity_*}.
 */
public class GpuiActivity extends GpuiInputActivity {
    private static final String TAG = "GpuiActivity";

    /** Whether the native .so has been loaded via System.loadLibrary. */
    private static volatile boolean sNativeLibLoaded = false;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // The AndroidX SplashScreen API must be installed before super.onCreate().
        SplashScreen splash = SplashScreen.installSplashScreen(this);

        if (!sNativeLibLoaded) {
            try {
                ActivityInfo ai = getPackageManager().getActivityInfo(
                        getComponentName(), PackageManager.GET_META_DATA);
                String libName = ai.metaData.getString("android.app.lib_name");
                if (libName != null) {
                    System.loadLibrary(libName);
                    sNativeLibLoaded = true;
                }
            } catch (PackageManager.NameNotFoundException e) {
                Log.e(TAG, "own activity not found", e);
            } catch (UnsatisfiedLinkError e) {
                // Already loaded by the Application or by NativeActivity: fine.
                sNativeLibLoaded = true;
            }
        }

        // Keep the splash screen until the native side has drawn its first frame.
        splash.setKeepOnScreenCondition(() -> !isNativeReady());

        super.onCreate(savedInstanceState);
    }

    private boolean isNativeReady() {
        if (!sNativeLibLoaded) {
            return false;
        }
        try {
            return nativeIsInitialized();
        } catch (UnsatisfiedLinkError e) {
            return false;
        }
    }

    /** A singleTask activity receives later intents here; subclasses route them. */
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
    }

    /** gpui-mobile: whether the first frame has been rendered. */
    private static native boolean nativeIsInitialized();
}
