plugins {
    alias(libs.plugins.android.library) apply false
    alias(libs.plugins.kotlin.multiplatform) apply false
    alias(libs.plugins.android.kotlin.multiplatform.library) apply false
}

allprojects {
    group = "io.github.vafu.mist"
    version = "0.1.0-SNAPSHOT"
}

val repositoryRoot = layout.projectDirectory.dir("../..")
val coreDirectory = repositoryRoot.dir("core")
val sdkDirectory = coreDirectory.dir("mist-sdk")
val kmpDirectory = repositoryRoot.dir("mist-connect/kmp")
val kmpRustCrates = listOf(
    "core",
    "native",
    "extensions/blobs",
    "extensions/notifications",
    "extensions/clipboard",
    "extensions/files",
    "extensions/media",
    "extensions/vaults",
    "extensions/zipline",
).map { kmpDirectory.dir(it) }
val mistRustInputDirs = (
    listOf(
        coreDirectory.dir("mist"),
        coreDirectory.dir("mist-core"),
        sdkDirectory,
        repositoryRoot.dir("extensions"),
    ) + kmpRustCrates.map { it.dir("src") }
).map { it.asFile }
val mistRustInputFiles = (
    listOf(
        repositoryRoot.file("Cargo.toml").asFile,
        repositoryRoot.file("Cargo.lock").asFile,
    ) + kmpRustCrates.map { it.file("Cargo.toml").asFile }
)
extra["mistRustInputDirs"] = mistRustInputDirs
extra["mistRustInputFiles"] = mistRustInputFiles

val uniffiConfigNames = listOf(
    "mist_sdk",
    "mist_kmp_core",
    "mist_kmp_ext_blobs",
    "mist_ext_notifications",
    "mist_kmp_ext_notifications",
    "mist_ext_clipboard",
    "mist_kmp_ext_clipboard",
    "mist_ext_files",
    "mist_kmp_ext_files",
    "mist_ext_media",
    "mist_kmp_ext_media",
    "mist_ext_vault",
    "mist_kmp_ext_vaults",
    "mist_ext_zipline",
    "mist_kmp_ext_zipline",
)
val uniffiConfigs = uniffiConfigNames.associateWith {
    layout.projectDirectory.file("uniffi/$it.toml")
}
val bindingsOutput = layout.buildDirectory.dir("generated/mist-uniffi-all")
val bindgenRoot = layout.buildDirectory.dir("tools/gobley-uniffi-bindgen")
val bindgen = bindgenRoot.map { it.file("bin/gobley-uniffi-bindgen") }
val hostLibraryName = when {
    System.getProperty("os.name").startsWith("Mac", ignoreCase = true) -> "libmist_kmp.dylib"
    System.getProperty("os.name").startsWith("Windows", ignoreCase = true) -> "mist_kmp.dll"
    else -> "libmist_kmp.so"
}
val hostLibrary = repositoryRoot.file("target/debug/$hostLibraryName")

val installGobleyBindgen by tasks.registering(Exec::class) {
    group = "uniffi"
    description = "Installs the pinned Gobley UniFFI generator"
    commandLine(
        "cargo", "install", "--locked",
        "--version", libs.versions.gobley.get(),
        "--root", bindgenRoot.get().asFile.absolutePath,
        "gobley-uniffi-bindgen",
    )
    outputs.file(bindgen)
}

val buildMistKmpHostLibrary by tasks.registering(Exec::class) {
    group = "uniffi"
    description = "Builds the Mist KMP native metadata library"
    workingDir(repositoryRoot)
    commandLine("cargo", "build", "--package", "mist-kmp-native")
    inputs.files(mistRustInputFiles)
    for (dir in mistRustInputDirs) {
        inputs.dir(dir)
    }
    outputs.file(hostLibrary)
}

val cleanMistKmpBindings by tasks.registering(Delete::class) {
    delete(bindingsOutput)
}

val generateMistKmpBindings by tasks.registering(Exec::class) {
    group = "uniffi"
    description = "Generates Kotlin Multiplatform bindings for the Mist KMP SDK"
    dependsOn(installGobleyBindgen, buildMistKmpHostLibrary, cleanMistKmpBindings)
    workingDir(repositoryRoot)
    val args = mutableListOf(bindgen.get().asFile.absolutePath, "--library")
    for ((crate, config) in uniffiConfigs) {
        args += listOf("--crate-configs", "$crate=${config.asFile.absolutePath}")
    }
    args += listOf("--out-dir", bindingsOutput.get().asFile.absolutePath)
    args += hostLibrary.asFile.absolutePath
    commandLine(args)
    inputs.file(bindgen)
    inputs.file(hostLibrary)
    inputs.files(uniffiConfigs.values)
    outputs.dir(bindingsOutput)
}
