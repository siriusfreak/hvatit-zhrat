// Android shell of «Хватит жрать»: the Rust app (gpui + gpui-mobile, crate hz-mobile → libhvatit_mobile.so,
// built by ../build-android.sh with cargo-ndk into app/src/main/jniLibs) in a NativeActivity, plus the Kotlin
// bridges of ../BRIDGE.md.
pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "hvatit"
include(":app")
