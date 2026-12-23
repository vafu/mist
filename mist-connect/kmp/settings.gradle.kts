pluginManagement {
    resolutionStrategy {
        eachPlugin {
            if (requested.id.id.startsWith("com.android.")) {
                useModule("com.android.tools.build:gradle:${requested.version}")
            }
        }
    }
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "mist-kmp"

include(":native")
include(":mist-kmp-core")
include(":extensions:mist-kmp-ext-blobs")
include(":extensions:mist-kmp-ext-notifications")
include(":extensions:mist-kmp-ext-clipboard")
include(":extensions:mist-kmp-ext-files")
include(":extensions:mist-kmp-ext-media")
include(":extensions:mist-kmp-ext-vaults")
include(":extensions:mist-kmp-ext-zipline")
