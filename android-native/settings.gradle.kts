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
        exclusiveContent {
            forRepository { maven("https://jitpack.io") }
            filter { includeModule("cz.adaptech.tesseract4android", "tesseract4android") }
        }
        exclusiveContent {
            forRepository {
                ivy {
                    url = uri("https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/")
                    patternLayout { artifact("[revision]/[artifact].[ext]") }
                    metadataSources { artifact() }
                }
            }
            filter { includeGroup("org.tesseract-ocr.tessdata-fast") }
        }
    }
}
rootProject.name = "MeshTalk"
include(":app")
