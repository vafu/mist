plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.compose.compiler)
}

val irohRepository = rootProject.projectDir.resolve("../../../iroh-kmp")
val mistRepository = rootProject.projectDir.resolve("../..")
val nativeOutput = layout.buildDirectory.dir("native/android")
val androidSdk = providers.environmentVariable("ANDROID_HOME")
    .orElse("${System.getProperty("user.home")}/Android/Sdk")
val androidNdk = androidSdk.map { "$it/ndk/30.0.16248370" }

val buildIrohNative by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds the Rust Iroh runtime for Android arm64"
    workingDir(irohRepository)
    environment("ANDROID_HOME", androidSdk.get())
    environment("ANDROID_NDK_HOME", androidNdk.get())
    commandLine(
        "cargo", "ndk",
        "--target", "arm64-v8a",
        "--target", "x86_64",
        "--platform", "26",
        "--output-dir", nativeOutput.get().asFile,
        "build", "--release", "--package", "iroh-kmp-native",
    )
    inputs.files(
        irohRepository.resolve("Cargo.toml"),
        irohRepository.resolve("Cargo.lock"),
    )
    inputs.dir(irohRepository.resolve("iroh-runtime/native/src"))
    outputs.files(
        nativeOutput.map { it.file("arm64-v8a/libiroh_kmp_native.so") },
        nativeOutput.map { it.file("x86_64/libiroh_kmp_native.so") },
    )
}

val buildMistNative by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds the Rust Mist runtime for Android arm64"
    workingDir(mistRepository)
    environment("ANDROID_HOME", androidSdk.get())
    environment("ANDROID_NDK_HOME", androidNdk.get())
    commandLine(
        "cargo", "ndk",
        "--target", "arm64-v8a",
        "--target", "x86_64",
        "--platform", "26",
        "--output-dir", nativeOutput.get().asFile,
        "build", "--release", "--package", "mist-connect-ffi",
    )
    inputs.files(
        mistRepository.resolve("Cargo.toml"),
        mistRepository.resolve("Cargo.lock"),
        mistRepository.resolve("core/mist-core/Cargo.toml"),
        mistRepository.resolve("core/mist-core/build.rs"),
        mistRepository.resolve("core/mist-sdk/Cargo.toml"),
        mistRepository.resolve("mist-connect/ffi/Cargo.toml"),
    )
    inputs.dir(mistRepository.resolve("core/mist-core/proto"))
    inputs.dir(mistRepository.resolve("core/mist-core/src"))
    inputs.dir(mistRepository.resolve("core/mist-sdk/src"))
    inputs.dir(mistRepository.resolve("extensions"))
    inputs.dir(mistRepository.resolve("mist-connect/ffi/src"))
    outputs.files(
        nativeOutput.map { it.file("arm64-v8a/libmist_connect.so") },
        nativeOutput.map { it.file("x86_64/libmist_connect.so") },
    )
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
    sourceSets.getByName("main").jniLibs.directories.add(nativeOutput.get().asFile.absolutePath)
}

tasks.named("preBuild").configure { dependsOn(buildIrohNative, buildMistNative) }

dependencies {
    implementation(project(":"))
    implementation("androidx.core:core-ktx:1.15.0")
    implementation(libs.androidx.activity.compose)
    implementation(libs.compose.material3)
}
