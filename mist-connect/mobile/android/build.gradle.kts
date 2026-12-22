plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.compose.compiler)
}

android {
    namespace = "io.github.vafu.mist.android"
    compileSdk = 37

    defaultConfig {
        applicationId = "io.github.vafu.mist"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
    }

    buildTypes.getByName("release") {
        proguardFiles(
            getDefaultProguardFile("proguard-android-optimize.txt"),
            "proguard-rules.pro",
        )
    }

    buildFeatures {
        aidl = true
        compose = true
    }
}

dependencies {
    implementation(project(":"))
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.startup:startup-runtime:1.2.0")
    implementation(libs.androidx.activity.compose)
    implementation(libs.compose.material3)
}
