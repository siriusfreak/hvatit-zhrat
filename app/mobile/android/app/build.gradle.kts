// The app module. The Rust library is built outside Gradle (../../build-android.sh: cargo ndk → src/main/jniLibs);
// Gradle packages it with the Kotlin bridges and the gpui-mobile Java helpers.
//
// Flavors (ADR A13): `play` — no media permission (Photo Picker, camera, "Share"), for Google Play;
// `auto` — READ_MEDIA_IMAGES, the MediaStore scanner and ML Kit labelling, for sideload / limited distribution.
plugins {
    alias(libs.plugins.android.application)
}

val hzVersionName: String = providers.gradleProperty("hz.versionName").get()
val hzVersionCode: Int = providers.gradleProperty("hz.versionCode").get().toInt()
val hzAbis: List<String> = providers.gradleProperty("hz.abis").get().split(',').map { it.trim() }.filter { it.isNotEmpty() }

// Release signing with the upload key from the environment (the CI's secrets, or a secret manager's run command).
// Without HZ_UPLOAD_KEYSTORE the release build stays unsigned (*-release-unsigned.apk / an unsigned .aab), never
// debug-signed.
val uploadKeystore: String? = providers.environmentVariable("HZ_UPLOAD_KEYSTORE").orNull?.takeIf { it.isNotBlank() }

fun requiredEnv(name: String): String =
    providers.environmentVariable(name).orNull?.takeIf { it.isNotEmpty() }
        ?: throw GradleException("$name must be set together with HZ_UPLOAD_KEYSTORE")

android {
    namespace = "ru.siriusfrk.hvatit"
    compileSdk = 36
    // AGP strips the prebuilt .so with this NDK's llvm-strip (and checks the 16 KB alignment of the APK).
    ndkVersion = "29.0.14206865"

    defaultConfig {
        applicationId = "ru.siriusfrk.hvatit"
        minSdk = 26 // Vulkan 1.0 (wgpu) and Health Connect's SDK
        targetSdk = 36
        versionCode = hzVersionCode
        versionName = hzVersionName

        ndk {
            // The ABIs the Rust library was built for (build-android.sh --abi passes -Phz.abis): arm64-v8a for
            // phones, x86_64 for CI emulators. An APK must not carry an ABI without libhvatit_mobile.so (ML Kit
            // ships x86_64 too): an x86_64 device would pick it and find no app library.
            abiFilters += hzAbis
        }
        // NativeActivity loads lib<nativeLibraryName>.so: [lib] name of crates/hz-mobile.
        manifestPlaceholders["nativeLibraryName"] = "hvatit_mobile"
    }

    flavorDimensions += "distribution"
    productFlavors {
        create("play") {
            dimension = "distribution"
        }
        create("auto") {
            dimension = "distribution"
        }
    }

    signingConfigs {
        if (uploadKeystore != null) {
            create("upload") {
                storeFile = file(uploadKeystore)
                storePassword = requiredEnv("HZ_UPLOAD_KEYSTORE_PASSWORD")
                keyAlias = requiredEnv("HZ_UPLOAD_KEY_ALIAS")
                keyPassword = requiredEnv("HZ_UPLOAD_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("upload")
            // Native symbols for Play Console crash reports: the Rust library keeps its symbol table (cargo profile
            // `android-release`, build-android.sh --release); AGP extracts it and strips the copy in the APK/AAB.
            ndk {
                debugSymbolLevel = "SYMBOL_TABLE"
            }
        }
        debug {
            isDebuggable = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        buildConfig = true
    }

    packaging {
        jniLibs {
            // Uncompressed and 16 KB-aligned in the APK, mapped straight from it.
            useLegacyPackaging = false
        }
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }

    lint {
        // The Rust side is not visible to lint: JNI-only entry points look unused.
        disable += setOf("UnusedResources")
        checkReleaseBuilds = true
        abortOnError = true
        warningsAsErrors = false
    }
}

dependencies {
    implementation(libs.androidx.core)
    implementation(libs.androidx.splashscreen)
    implementation(libs.androidx.browser)
    implementation(libs.androidx.activity)
    implementation(libs.androidx.health.connect)
    implementation(libs.androidx.work)
    implementation(libs.androidx.exifinterface)
    implementation(libs.kotlinx.coroutines.android)

    // On-device labelling of new photos (bundled model, ~6 MB): only the scanner of the `auto` flavor uses it.
    "autoImplementation"(libs.mlkit.image.labeling)

    testImplementation(libs.junit)
    testImplementation(libs.json)
}
