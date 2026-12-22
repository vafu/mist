import org.jetbrains.kotlin.gradle.tasks.KotlinCompilationTask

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

val repositoryRoot = layout.projectDirectory.dir("../..")
val coreDirectory = repositoryRoot.dir("core")
val sdkDirectory = coreDirectory.dir("mist-sdk")
val ffiDirectory = repositoryRoot.dir("mist-connect/ffi")
val mistRustInputDirs = listOf(
    coreDirectory.dir("mist"),
    coreDirectory.dir("mist-core"),
    sdkDirectory,
    repositoryRoot.dir("extensions"),
    ffiDirectory,
).map { it.asFile }
val mistRustInputFiles = listOf(
    repositoryRoot.file("Cargo.toml").asFile,
    repositoryRoot.file("Cargo.lock").asFile,
)
extra["mistRustInputDirs"] = mistRustInputDirs
extra["mistRustInputFiles"] = mistRustInputFiles
val uniffiConfig = layout.projectDirectory.file("uniffi.toml")
val sdkUniffiConfig = layout.projectDirectory.file("uniffi-sdk.toml")
val notificationsUniffiConfig = layout.projectDirectory.file("uniffi-notifications.toml")
val clipboardUniffiConfig = layout.projectDirectory.file("uniffi-clipboard.toml")
val filesUniffiConfig = layout.projectDirectory.file("uniffi-files.toml")
val mediaUniffiConfig = layout.projectDirectory.file("uniffi-media.toml")
val vaultUniffiConfig = layout.projectDirectory.file("uniffi-vault.toml")
val bindingsOutput = layout.buildDirectory.dir("generated/mist-uniffi")
val bindgenRoot = layout.buildDirectory.dir("tools/gobley-uniffi-bindgen")
val bindgen = bindgenRoot.map { it.file("bin/gobley-uniffi-bindgen") }
val hostLibraryName = when {
    System.getProperty("os.name").startsWith("Mac", ignoreCase = true) -> "libmist_connect.dylib"
    System.getProperty("os.name").startsWith("Windows", ignoreCase = true) -> "mist_connect.dll"
    else -> "libmist_connect.so"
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

val buildMistHostLibrary by tasks.registering(Exec::class) {
    group = "uniffi"
    description = "Builds Mist metadata for binding generation"
    workingDir(repositoryRoot)
    commandLine("cargo", "build", "--package", "mist-connect-ffi")
    inputs.files(mistRustInputFiles)
    for (dir in mistRustInputDirs) {
        inputs.dir(dir)
    }
    outputs.file(hostLibrary)
}

val cleanMistBindings by tasks.registering(Delete::class) {
    delete(bindingsOutput)
}

val generateMistBindings by tasks.registering(Exec::class) {
    group = "uniffi"
    description = "Generates Kotlin Multiplatform bindings for Mist"
    dependsOn(installGobleyBindgen, buildMistHostLibrary, cleanMistBindings)
    workingDir(repositoryRoot)
    commandLine(
        bindgen.get().asFile.absolutePath,
        "--library",
        "--crate-configs", "mist_sdk=${sdkUniffiConfig.asFile.absolutePath}",
        "--crate-configs", "mist_connect=${uniffiConfig.asFile.absolutePath}",
        "--crate-configs", "mist_ext_notifications=${notificationsUniffiConfig.asFile.absolutePath}",
        "--crate-configs", "mist_ext_clipboard=${clipboardUniffiConfig.asFile.absolutePath}",
        "--crate-configs", "mist_ext_files=${filesUniffiConfig.asFile.absolutePath}",
        "--crate-configs", "mist_ext_media=${mediaUniffiConfig.asFile.absolutePath}",
        "--crate-configs", "mist_ext_vault=${vaultUniffiConfig.asFile.absolutePath}",
        "--out-dir", bindingsOutput.get().asFile.absolutePath,
        hostLibrary.asFile.absolutePath,
    )
    inputs.file(bindgen)
    inputs.file(hostLibrary)
    inputs.files(
        uniffiConfig,
        sdkUniffiConfig,
        notificationsUniffiConfig,
        clipboardUniffiConfig,
        filesUniffiConfig,
        mediaUniffiConfig,
        vaultUniffiConfig,
    )
    outputs.dir(bindingsOutput)
}

tasks.withType<KotlinCompilationTask<*>>().configureEach {
    dependsOn(generateMistBindings)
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
        commonMain {
            kotlin.srcDir(bindingsOutput.map { it.dir("commonMain/kotlin") })
        }
        commonMain.dependencies {
            api(libs.iroh.runtime)
            implementation(libs.compose.foundation)
            implementation(libs.compose.material3)
            implementation(libs.compose.runtime)
            implementation(libs.compose.ui)
            implementation(libs.kotlinx.coroutines.core)
            implementation(libs.kotlinx.atomicfu)
        }
        androidMain {
            kotlin.srcDir(bindingsOutput.map { it.dir("androidMain/kotlin") })
        }
        androidMain.dependencies {
            implementation(libs.google.code.scanner)
            implementation("net.java.dev.jna:jna:${libs.versions.jna.get()}@aar")
        }
        commonTest.dependencies {
            implementation(kotlin("test"))
        }
    }
}
