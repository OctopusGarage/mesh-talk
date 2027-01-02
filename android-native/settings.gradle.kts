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
            forRepository {
                ivy {
                    url = uri("https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/")
                    patternLayout { artifact("[revision]") }
                    metadataSources { artifact() }
                }
            }
            filter { includeModule("org.ggml", "whisper.cpp") }
        }
        exclusiveContent {
            forRepository {
                ivy {
                    url = uri("https://huggingface.co/ggerganov/whisper.cpp/resolve/")
                    patternLayout { artifact("[revision]/[artifact].[ext]") }
                    metadataSources { artifact() }
                }
            }
            filter { includeModule("org.ggml.models", "ggml-tiny-q5_1") }
        }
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
