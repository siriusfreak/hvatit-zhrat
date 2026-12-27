# R8 rules of the release build. Rust reaches these classes and members through JNI by name, so R8 must neither
# remove nor rename them.

# gpui-mobile's Java helpers: its Rust code loads them by name (find_app_class) and calls methods by name
# (gpuiShowKeyboard, GpuiDeepLink.getInitialLink, GpuiPlatformView.pauseAll, …) and exports
# Java_dev_gpui_mobile_* natives.
-keep class dev.gpui.mobile.** { *; }

# The bridge: Rust calls NativeBridge.call(String, String, long) and implements the native methods
# (Java_ru_siriusfrk_hvatit_NativeBridge_*); nativeInit hands Rust this class.
-keep class ru.siriusfrk.hvatit.NativeBridge {
    public static void call(java.lang.String, java.lang.String, long);
    native <methods>;
}

# gpui-mobile asks the host Activity before opening a URL (jni.rs open_url → gpuiOpenUrl).
-keep class ru.siriusfrk.hvatit.MainActivity {
    public boolean gpuiOpenUrl(java.lang.String);
}

# NativeActivity is named in the manifest and created by the framework.
-keep class android.app.NativeActivity { *; }

# Stack traces in Play Console stay readable with the mapping file.
-keepattributes SourceFile,LineNumberTable
-renamesourcefileattribute SourceFile
