plugins {
    alias(libs.plugins.android.library)
}

val mistRoot = rootProject.projectDir.resolve("../..")
val mistRustInputDirs = (rootProject.extra["mistRustInputDirs"] as List<*>).map { it as java.io.File }
val mistRustInputFiles = (rootProject.extra["mistRustInputFiles"] as List<*>).map { it as java.io.File }
val nativeOutput = layout.buildDirectory.dir("native/android")
val androidSdk = providers.environmentVariable("ANDROID_HOME")
    .orElse("${System.getProperty("user.home")}/Android/Sdk")
val androidNdk = androidSdk.map { "$it/ndk/30.0.16248370" }

val buildMistKmpNative by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds the Mist KMP Rust runtime for Android"
    workingDir(mistRoot)
    environment("ANDROID_HOME", androidSdk.get())
    environment("ANDROID_NDK_HOME", androidNdk.get())
    commandLine(
        "cargo", "ndk",
        "--target", "arm64-v8a",
        "--target", "x86_64",
        "--platform", "26",
        "--output-dir", nativeOutput.get().asFile.absolutePath,
        "build", "--release", "--package", "mist-kmp-native",
    )
    inputs.files(mistRustInputFiles)
    for (dir in mistRustInputDirs) {
        inputs.dir(dir)
    }
    outputs.files(
        nativeOutput.map { it.file("arm64-v8a/libmist_kmp.so") },
        nativeOutput.map { it.file("x86_64/libmist_kmp.so") },
    )
}

android {
    namespace = "io.github.vafu.mist.kmp.nativebridge"
    compileSdk = 37

    defaultConfig {
        minSdk = 26
    }

    sourceSets.getByName("main").jniLibs.directories.add(nativeOutput.get().asFile.absolutePath)
}

tasks.named("preBuild").configure {
    dependsOn(buildMistKmpNative)
}
