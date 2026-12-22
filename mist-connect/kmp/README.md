# Mist KMP SDK

Reusable Kotlin Multiplatform bindings for the Mist runtime and its optional
extensions. Android is the configured target today; the generated bindings use
the same UniFFI/Gobley pipeline as the Mist mobile application.

## Modules

| Module | Kotlin packages | Purpose |
| --- | --- | --- |
| `:mist-kmp-core` | `io.github.vafu.mist.sdk`, `io.github.vafu.mist.kmp` | `AppConfig`/device/pairing types, `MistKmpRuntime`, `MistDevices`, `MistPairing` |
| `:extensions:mist-kmp-ext-blobs` | `io.github.vafu.mist.kmp.ext.blobs` | Shared blob service handle (`attachBlobs`) |
| `:extensions:mist-kmp-ext-notifications` | `io.github.vafu.mist.ext.notifications`, `io.github.vafu.mist.kmp.ext.notifications` | Notification channel (`attachNotifications`) |
| `:extensions:mist-kmp-ext-clipboard` | `io.github.vafu.mist.ext.clipboard`, `io.github.vafu.mist.kmp.ext.clipboard` | Clipboard channel (`attachClipboard`) |
| `:extensions:mist-kmp-ext-files` | `io.github.vafu.mist.ext.files`, `io.github.vafu.mist.kmp.ext.files` | File transfer channel (`attachFiles`) |
| `:extensions:mist-kmp-ext-media` | `io.github.vafu.mist.ext.media`, `io.github.vafu.mist.kmp.ext.media` | Media channel (`attachMedia`) |
| `:extensions:mist-kmp-ext-vaults` | `io.github.vafu.mist.ext.vault`, `io.github.vafu.mist.kmp.ext.vaults` | Vault services (`attachVaults`) |
| `:native` | — | Packages `libmist_kmp.so` built from the Rust `mist-kmp-native` cdylib |

Every extension is a separate Gradle dependency. Feature extensions take the
`MistBlobs` handle returned by `attachBlobs`; `:native` is pulled transitively by
`:mist-kmp-core`. The Rust `mist-kmp-native` cdylib currently links all extension
components; a consumer that omits an extension Gradle module simply cannot call
that extension's Kotlin API.

## Usage

Create the minimal core runtime first, then attach the extension modules the
application needs:

```kotlin
val runtime = createMistKmpRuntime(
    AppConfig(appId = "io.example.app", secretNamespace = "io.example.app", stateDirectory = stateDir),
    DeviceInfo(displayName = "phone", deviceClass = DeviceClass.PHONE, platform = Platform.ANDROID),
    MistKmpOptions(platformSecrets = false, localOnly = false),
    secretStore,
)
val blobs = attachBlobs(runtime, "$stateDir/blobs")
val notifications = attachNotifications(runtime, blobs, "$stateDir/notifications")
val devices = runtime.deviceManager()
val pairing = runtime.pairing()
// ... use services ...
runtime.shutdown()
```

Each `MistKmpRuntime` owns a private two-worker Tokio runtime; constructors,
getters, and `shutdown()` block on it, while service operations are `suspend`
wrappers that execute on the owned runtime. Dropping a pending Kotlin operation
aborts the spawned Rust task. Notification posting, clipboard access, media
integration and other platform UI remain the consuming application's
responsibility.

## Consuming the SDK

In another Gradle KMP project, include this build and substitute the module
coordinates:

```kotlin
// settings.gradle.kts
includeBuild("../mist-connect/kmp") {
    dependencySubstitution {
        substitute(module("io.github.vafu.mist:mist-kmp-core")).using(project(":mist-kmp-core"))
        substitute(module("io.github.vafu.mist:mist-kmp-ext-notifications"))
            .using(project(":extensions:mist-kmp-ext-notifications"))
        // ... other extensions as needed
    }
}
```

The Mist mobile application in `mist-connect/mobile` is the validation consumer:
it keeps its Compose UI and Android foreground/notification glue, while all
runtime/extension bindings come from this SDK.

## Build

Bindings are generated from `mist-kmp-native` with the pinned Gobley generator
(`uniffi/*.toml` holds one config per Rust/UniFFI component). Native libraries
are built with `cargo ndk` for `arm64-v8a` and `x86_64`, API 26, using NDK
`30.0.16248370`.

```sh
ANDROID_HOME=/path/to/Android/Sdk ./gradlew \
  :mist-kmp-core:compileAndroidMain \
  :extensions:mist-kmp-ext-notifications:compileAndroidMain \
  :native:assembleRelease --offline
```

The native release build requires the Android NDK and Cargo; the Rust unit tests
cover minimal runtime wrappers and attaching every extension:

```sh
cargo test -p mist-kmp-core -p mist-kmp-native --all-features
```
