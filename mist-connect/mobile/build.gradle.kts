plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.kotlin.multiplatform)
    alias(libs.plugins.android.kotlin.multiplatform.library)
    alias(libs.plugins.compose.multiplatform)
    alias(libs.plugins.compose.compiler)
    alias(libs.plugins.kotlin.atomicfu)
}

allprojects {
    group = "io.github.vafu.mist"
    version = "0.1.0-SNAPSHOT"
}

kotlin {
    explicitApi()

    android {
        namespace = "io.github.vafu.mist.mobile"
        compileSdk = 37
        minSdk = 26

        withHostTest {}
    }

    sourceSets {
        commonMain.dependencies {
            api(libs.mist.kmp.core)
            api(libs.mist.kmp.ext.blobs)
            api(libs.mist.kmp.ext.notifications)
            api(libs.mist.kmp.ext.clipboard)
            api(libs.mist.kmp.ext.files)
            api(libs.mist.kmp.ext.media)
            api(libs.mist.kmp.ext.vaults)
            implementation(libs.compose.foundation)
            implementation(libs.compose.material3)
            implementation(libs.compose.runtime)
            implementation(libs.compose.ui)
            implementation(libs.kotlinx.coroutines.core)
            implementation(libs.kotlinx.atomicfu)
        }
        androidMain.dependencies {
            implementation(libs.google.code.scanner)
        }
        commonTest.dependencies {
            implementation(kotlin("test"))
        }
    }
}
