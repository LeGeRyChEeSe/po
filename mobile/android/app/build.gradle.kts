plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "dev.po.remote"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.po.remote"
        minSdk = 26
        targetSdk = 35
        // The release workflow gives the tag's version (PO_VERSION=1.2.3): the app compares it
        // with the latest release to offer updates. 1.2.3 is code 10203.
        val version = System.getenv("PO_VERSION")?.takeIf { it.matches(Regex("""\d+\.\d+\.\d+""")) } ?: "0.1.0"
        val (major, minor, patch) = version.split('.').map { it.toInt() }
        versionCode = major * 10000 + minor * 100 + patch
        versionName = version
        // GitHub itself; a debug build can point elsewhere from its settings.
        buildConfigField("String", "GITHUB_API", "\"https://api.github.com\"")
        buildConfigField("String", "GITHUB_WEB", "\"https://github.com\"")
        // Po's repository: where the app's updates come from.
        buildConfigField("String", "UPSTREAM", "\"LeGeRyChEeSe/po\"")
        // Tests only: where a build looks for updates instead of GitHub (PO_UPDATE_API at build
        // time, e.g. a fake release server on the PC); a debug build checks only then.
        buildConfigField("String", "UPDATE_API", "\"${System.getenv("PO_UPDATE_API") ?: ""}\"")
        buildConfigField("String", "EXTRA_HOSTS", "\"\"")
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    signingConfigs {
        create("release") {
            System.getenv("PO_KEYSTORE")?.takeIf { it.isNotBlank() }?.let { path ->
                storeFile = file(path)
                storePassword = System.getenv("PO_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("PO_KEY_ALIAS")
                keyPassword = System.getenv("PO_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        debug {
            // Installs next to the release app (another package, named "Po (debug)") instead of
            // fighting its signature.
            applicationIdSuffix = ".debug"
            // The emulator reaches the PC it runs on at 10.0.2.2.
            buildConfigField("String", "EXTRA_HOSTS", "\"10.0.2.2\"")
        }
        release {
            isMinifyEnabled = false
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // The release key when PO_KEYSTORE names one (the release workflow), else the debug
            // key: still installable by adb.
            signingConfig = signingConfigs.getByName(if (System.getenv("PO_KEYSTORE").isNullOrBlank()) "debug" else "release")
        }
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    packaging { jniLibs { useLegacyPackaging = false } }
}

kotlin { compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) } }

dependencies {
    val bom = platform("androidx.compose:compose-bom:2025.08.00")
    implementation(bom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-core")
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.core:core-ktx:1.16.0")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.9.2")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
    // UniFFI's Kotlin bindings call the Rust library through JNA.
    implementation("net.java.dev.jna:jna:5.17.0@aar")
    debugImplementation("androidx.compose.ui:ui-tooling")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
}
