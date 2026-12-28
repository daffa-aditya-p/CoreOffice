plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "org.coreoffice"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.coreoffice"
        minSdk = 24
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0-m2"
        ndk {
            abiFilters += "arm64-v8a"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
    packaging {
        jniLibs {
            // Engine .so is huge; keep it uncompressed and page-aligned
            // so it can be mapped directly from the APK.
            useLegacyPackaging = false
        }
    }
}

dependencies {
    // No AndroidX in this slice: plain Activity/View keeps the APK and
    // the dependency surface minimal until the real chrome lands.
}
