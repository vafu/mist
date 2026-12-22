pluginManagement {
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

rootProject.name = "mist-mobile"

include(":android")

includeBuild("../kmp") {
    dependencySubstitution {
        substitute(module("io.github.vafu.mist:mist-kmp-core")).using(project(":mist-kmp-core"))
        substitute(module("io.github.vafu.mist:mist-kmp-ext-blobs")).using(project(":extensions:mist-kmp-ext-blobs"))
        substitute(module("io.github.vafu.mist:mist-kmp-ext-notifications")).using(project(":extensions:mist-kmp-ext-notifications"))
        substitute(module("io.github.vafu.mist:mist-kmp-ext-clipboard")).using(project(":extensions:mist-kmp-ext-clipboard"))
        substitute(module("io.github.vafu.mist:mist-kmp-ext-files")).using(project(":extensions:mist-kmp-ext-files"))
        substitute(module("io.github.vafu.mist:mist-kmp-ext-media")).using(project(":extensions:mist-kmp-ext-media"))
        substitute(module("io.github.vafu.mist:mist-kmp-ext-vaults")).using(project(":extensions:mist-kmp-ext-vaults"))
    }
}
