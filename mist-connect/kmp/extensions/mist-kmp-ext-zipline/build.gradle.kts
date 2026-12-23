import org.jetbrains.kotlin.gradle.tasks.KotlinCompilationTask

plugins {
    alias(libs.plugins.kotlin.multiplatform)
    alias(libs.plugins.android.kotlin.multiplatform.library)
    alias(libs.plugins.kotlin.atomicfu)
}

val allBindings = rootProject.layout.buildDirectory.dir("generated/mist-uniffi-all")
val moduleBindings = layout.buildDirectory.dir("generated/mist-uniffi")
val generateBindings by tasks.registering(Sync::class) {
    dependsOn(":generateMistKmpBindings")
    from(allBindings)
    include(
        "commonMain/kotlin/io/github/vafu/mist/ext/zipline/**",
        "androidMain/kotlin/io/github/vafu/mist/ext/zipline/**",
        "commonMain/kotlin/io/github/vafu/mist/kmp/ext/zipline/**",
        "androidMain/kotlin/io/github/vafu/mist/kmp/ext/zipline/**",
    )
    into(moduleBindings)
}

tasks.withType<KotlinCompilationTask<*>>().configureEach {
    dependsOn(generateBindings)
}

tasks.matching { it.name == "prepareAndroidMainArtProfile" }.configureEach {
    dependsOn(generateBindings)
}

kotlin {
    explicitApi()

    android {
        namespace = "io.github.vafu.mist.kmp.ext.zipline"
        compileSdk = 37
        minSdk = 26
    }

    sourceSets {
        commonMain {
            kotlin.srcDir(moduleBindings.map { it.dir("commonMain/kotlin") })
            dependencies {
                api(libs.kotlinx.coroutines.core)
                implementation(libs.kotlinx.atomicfu)
                api(project(":mist-kmp-core"))
            }
        }
        androidMain {
            kotlin.srcDir(moduleBindings.map { it.dir("androidMain/kotlin") })
            dependencies {
                implementation(libs.androidx.annotation)
                implementation("net.java.dev.jna:jna:${libs.versions.jna.get()}@aar")
            }
        }
    }
}
