import java.security.MessageDigest
import java.util.HexFormat

plugins {
    id("com.android.application") version "8.13.2"
    id("org.jetbrains.kotlin.android") version "2.2.21"
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.21"
}

val workspace = rootDir.parentFile
val product = providers.fileContents(layout.projectDirectory.file("../../Cargo.toml"))
    .asText.get().substringAfter("[workspace.package]").substringBefore("[workspace.lints")
val baseVersion = Regex("""(?m)^version\s*=\s*"([0-9.]+)"$""").find(product)!!.groupValues[1]

// Only internal builds exist. Never fall back to an unsigned APK or a debug key.
val internalStore = System.getenv("MESH_TALK_ANDROID_KEYSTORE")
    ?.let { File(it) }?.takeIf { it.isAbsolute && it.isFile }?.canonicalFile
    ?.takeUnless { it.toPath().startsWith(workspace.canonicalFile.toPath()) }
val hasInternalSigning = internalStore != null &&
    listOf("STORE_PASSWORD", "KEY_ALIAS", "KEY_PASSWORD").all {
        !System.getenv("MESH_TALK_ANDROID_$it").isNullOrBlank()
    }
val requireInternalSigning = tasks.register("requireInternalSigning") {
    val configured = hasInternalSigning
    doLast {
        check(configured) {
            "Internal release signing requires an external keystore and all MESH_TALK_ANDROID_* credentials."
        }
    }
}

android {
    namespace = "org.octopusgarage.meshtalk"
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "org.octopusgarage.meshtalk.internal"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "$baseVersion-dev"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk { abiFilters += "arm64-v8a" }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures { compose = true }
    if (hasInternalSigning) {
        val internalRelease = signingConfigs.create("internalRelease") {
            storeFile = internalStore
            storePassword = System.getenv("MESH_TALK_ANDROID_STORE_PASSWORD")
            keyAlias = System.getenv("MESH_TALK_ANDROID_KEY_ALIAS")
            keyPassword = System.getenv("MESH_TALK_ANDROID_KEY_PASSWORD")
        }
        buildTypes.getByName("release").signingConfig = internalRelease
    }
    sourceSets["main"].res.srcDir(workspace.resolve("src-tauri/icons/android"))
}

kotlin { compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) } }

dependencies {
    // Require CallMediaDeviceTest on upgrades. Some native builds log ICE
    // credentials even when the Java API explicitly disables logging.
    implementation("io.github.webrtc-sdk:android:144.7559.15")
    implementation(platform("androidx.compose:compose-bom:2025.09.01"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-core")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.activity:activity-compose:1.11.0")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.9.4")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.9.4")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
    implementation("net.java.dev.jna:jna:5.17.0@aar")
    implementation("com.google.zxing:core:3.6.0")
    implementation("cz.adaptech.tesseract4android:tesseract4android:4.9.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("junit:junit:4.13.2")
}

// Fetch only the reviewed official fast models at build time. The app
// never needs a network connection, a language download or Play Services.
val modelRevision = "65727574dfcd264acbb0c3e07860e4e9e9b22185"
val modelHashes = providers.fileContents(rootProject.layout.projectDirectory.file("ocr-models.sha256"))
    .asText.get().trim().lines().associate { line ->
        val (hash, filename) = line.split("  ")
        filename to hash
    }
val ocrModels by configurations.creating {
    isCanBeConsumed = false
    isTransitive = false
}
for (name in modelHashes.keys) {
    val language = name.removeSuffix(".traineddata")
    dependencies.add(ocrModels.name, "org.tesseract-ocr.tessdata-fast:$language:$modelRevision@traineddata")
}
val ocrAssets = layout.buildDirectory.dir("generated/ocrAssets")
val packageOcrModels = tasks.register("packageOcrModels") {
    inputs.files(ocrModels)
    inputs.property("hashes", modelHashes)
    outputs.dir(ocrAssets)
    doLast {
        val dir = ocrAssets.get().dir("tessdata").asFile
        check(dir.deleteRecursively() && dir.mkdirs())
        val models = ocrModels.files.associateBy {
            // Gradle may add the revision when populating its artifact cache.
            it.nameWithoutExtension.removeSuffix("-$modelRevision") + ".traineddata"
        }
        check(models.keys == modelHashes.keys) { "Incomplete offline OCR model set" }
        for ((name, file) in models) {
            check(file.length() in 1..5_000_000L)
            val bytes = file.readBytes()
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            check(HexFormat.of().formatHex(digest) == modelHashes.getValue(name)) {
                "Unexpected OCR payload for $name"
            }
            dir.resolve(name).writeBytes(bytes)
        }
    }
}
android.sourceSets["main"].assets.srcDir(ocrAssets)
tasks.named("preBuild") { dependsOn(packageOcrModels) }

// Only the local recorder can request speech recognition. Build a CPU-only
// library from reviewed source and package one multilingual model.
val speechRevision = "96ec4d9823e9d0211944172da35f9f29134af990"
val speechSource by configurations.creating { isCanBeConsumed = false; isTransitive = false }
val speechModel by configurations.creating { isCanBeConsumed = false; isTransitive = false }
dependencies.add(speechSource.name, "org.ggml:whisper.cpp:$speechRevision@tar.gz")
dependencies.add(speechModel.name, "org.ggml.models:ggml-tiny-q5_1:5359861c739e955e79d9a303bcbc70fb988958b1@bin")

fun File.checkSpeechArtifact(bytes: Long, expected: String) {
    check(length() == bytes)
    val digest = MessageDigest.getInstance("SHA-256")
    inputStream().buffered().use { stream ->
        val chunk = ByteArray(65536)
        while (true) {
            val n = stream.read(chunk)
            if (n < 0) break
            digest.update(chunk, 0, n)
        }
    }
    check(HexFormat.of().formatHex(digest.digest()) == expected) { "Unexpected speech artifact" }
}

val speechSources = layout.buildDirectory.dir("generated/speechSource")
interface SpeechFileServices {
    @get:javax.inject.Inject val fs: FileSystemOperations
    @get:javax.inject.Inject val archives: ArchiveOperations
}
val speechFiles = objects.newInstance<SpeechFileServices>()
val prepareSpeech by tasks.registering {
    inputs.files(speechSource)
    outputs.dir(speechSources)
    doLast {
        val source = speechSource.singleFile
        source.checkSpeechArtifact(10070481, "4d46e659151f31535b3947e322a58b0c604d3cbe93dfb284294e989a19d25ad7")
        speechFiles.fs.sync {
            from(speechFiles.archives.tarTree(source))
            include("*/CMakeLists.txt", "*/LICENSE", "*/cmake/**", "*/src/**", "*/include/**", "*/ggml/**")
            into(speechSources)
        }
    }
}
val speechAssets = layout.buildDirectory.dir("generated/speechAssets")
val speechDigest = providers.fileContents(rootProject.layout.projectDirectory.file("speech-model.sha256"))
    .asText.get().trim().substringBefore(' ')
val packageSpeech by tasks.registering {
    inputs.files(speechModel)
    inputs.property("digest", speechDigest)
    outputs.dir(speechAssets)
    doLast {
        val file = speechModel.singleFile
        file.checkSpeechArtifact(32152673L, speechDigest)
        file.copyTo(speechAssets.get().file("speech/tiny.bin").asFile, overwrite = true)
    }
}

android {
    sourceSets["main"].assets.srcDir(speechAssets)
    androidResources.noCompress += "bin"
    defaultConfig.externalNativeBuild.cmake {
        arguments += listOf("-DWHISPER_ROOT=${speechSources.get().asFile}/whisper.cpp-$speechRevision",
            "-DANDROID_STL=c++_static")
        targets += "mesh_speech"
    }
    externalNativeBuild.cmake {
        path = file("src/main/cpp/CMakeLists.txt")
        version = "3.31.6"
    }
}
tasks.matching { it.name.startsWith("configureCMake") }.configureEach { dependsOn(prepareSpeech) }
tasks.named("preBuild") { dependsOn(prepareSpeech, packageSpeech) }

// The desktop CSS remains the single palette source. Fail on missing roles
// instead of silently drifting to Material defaults.
val themeDir = layout.buildDirectory.dir("generated/meshTheme")
val cssFile = workspace.resolve("frontend/src/index.css")
val generateMeshTheme = tasks.register("generateMeshTheme") {
    inputs.file(cssFile)
    outputs.dir(themeDir)
    doLast {
        val css = cssFile.readText()
        val roles = listOf("conversation-surface", "foreground", "card", "composer-surface",
            "primary", "primary-foreground", "muted", "muted-foreground", "border",
            "bubble-own", "bubble-own-foreground", "presence-online", "destructive")
        fun palette(selector: String) = Regex("""--([a-z-]+):\s*(\d+) (\d+)% (\d+)%;""")
            .findAll(css.substringAfter("$selector {", "").substringBefore("}"))
            .associate { match ->
                val (name, h, s, l) = match.destructured
                name to "Color.hsl(${h}f, ${s}f / 100f, ${l}f / 100f)"
            }
        val dark = palette(".dark")
        val palettes = mapOf("Light" to palette(":root"), "Dark" to dark, "Oled" to (dark + palette(".oled")))
        themeDir.get().file("MeshColors.kt").asFile.apply {
            parentFile.mkdirs()
            writeText(buildString {
                appendLine("package org.octopusgarage.meshtalk")
                appendLine("import androidx.compose.ui.graphics.Color")
                for ((name, values) in palettes) {
                    appendLine("internal val ${name}Colors = MeshColors(")
                    for (role in roles) appendLine("    ${role.replace('-', '_')} = ${values.getValue(role)},")
                    appendLine(")")
                }
            })
        }
    }
}
android.sourceSets["main"].java.srcDir(themeDir)
tasks.named("preBuild") { dependsOn(generateMeshTheme) }

// Each variant builds a single production-strength participant. The host
// generator shares the locked UniFFI version but needs no host build of Core.
val sdk = androidComponents.sdkComponents.sdkDirectory
val pinnedNdk = android.ndkVersion
val rustInputs = fileTree(workspace) {
    include("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml")
    include("crates/mesh-talk-app/**", "crates/mesh-talk-core/**", "crates/mesh-talk-protocol/**", "crates/mesh-talk-mobile-ffi/**")
}
fun Exec.configureCargo() {
    workingDir(workspace)
    // cargo-ndk may print its environment on panic. Do not forward unrelated credentials.
    setEnvironment(System.getenv().filterKeys { it in setOf(
        "HOME", "USERPROFILE", "USER", "PATH", "Path", "SystemRoot", "TEMP", "TMP", "TMPDIR",
        "CARGO_HOME", "CARGO_TARGET_DIR", "RUSTUP_HOME", "CARGO_NET_OFFLINE",
        "CARGO_PROFILE_DEV_DEBUG", "CARGO_PROFILE_DEV_INCREMENTAL"
    ) })
}
for (variant in listOf("debug", "release")) {
    val suffix = variant.replaceFirstChar(Char::uppercase)
    val generated = layout.buildDirectory.dir("generated/mesh/$variant").get()
    val jni = generated.dir("jniLibs")
    val kotlinSources = generated.dir("kotlin")
    val library = jni.file("arm64-v8a/libmesh_talk_mobile.so")
    val buildNative = tasks.register<Exec>("build${suffix}Participant") {
        if (variant == "release") dependsOn(requireInternalSigning)
        configureCargo()
        inputs.files(rustInputs)
        inputs.property("ndkVersion", pinnedNdk)
        // libsqlite3-sys forces memory-only TEMP on Android by default.
        // Core requires a spillable encrypted pager for participant_work.
        val scratchFlags = "-USQLITE_TEMP_STORE -DSQLITE_TEMP_STORE=2"
        inputs.property("sqlcipherFlags", scratchFlags)
        environment("LIBSQLITE3_FLAGS", scratchFlags)
        // cargo-ndk can also emit transitive JNI libraries. Keep the full
        // variant directory in the task graph, including additions/removals.
        outputs.dir(jni)
        doFirst {
            check(jni.asFile.deleteRecursively()) { "Could not clean generated JNI libraries" }
            val ndk = sdk.get().dir("ndk/$pinnedNdk").asFile
            environment("ANDROID_NDK_HOME", ndk)
            environment("ANDROID_NDK_ROOT", ndk)
            val tools = ndk.resolve("toolchains/llvm/prebuilt").listFiles()!!.single { it.isDirectory }
            environment("PATH", tools.resolve("bin").path + File.pathSeparator + System.getenv("PATH"))
        }
        commandLine("cargo", "ndk", "--platform", "26", "--target", "arm64-v8a",
            "--output-dir", jni.asFile, "build", "--locked", "--package", "mesh-talk-mobile-ffi", "--lib")
        if (variant == "release") {
            // UniFFI reads the ELF symbol table. Let AGP strip this one
            // intermediate library after generating its Kotlin bindings.
            val strip = "profile.release.package.mesh-talk-mobile-ffi.strip=\"debuginfo\""
            inputs.property("mobileStrip", strip)
            args("--release", "--config", strip)
        }
    }
    val bindings = tasks.register<Exec>("generate${suffix}Bindings") {
        configureCargo()
        dependsOn(buildNative)
        inputs.file(library)
        inputs.files(workspace.resolve("Cargo.lock"), workspace.resolve("crates/mesh-talk-mobile-ffi/src/bindgen.rs"))
        val binding = kotlinSources.file("uniffi/mesh_talk_mobile/mesh_talk_mobile.kt").asFile
        outputs.file(binding)
        doFirst {
            check(kotlinSources.asFile.deleteRecursively()) { "Could not clean generated bindings" }
            check(kotlinSources.asFile.mkdirs()) { "Could not create binding output directory" }
        }
        commandLine("cargo", "run", "--locked", "--package", "mesh-talk-mobile-ffi",
            "--bin", "mobile-bindgen", "--no-default-features", "--features", "bindgen",
            "--target-dir", layout.buildDirectory.dir("tools").get().asFile,
            "--", "generate", library.asFile, "--language", "kotlin",
            "--no-format", "--out-dir", kotlinSources.asFile)
        doLast {
            check(binding.isFile && binding.length() > 0) {
                "UniFFI produced no Mesh Talk bindings for $variant. Check the input ELF symbol table."
            }
        }
    }
    android.sourceSets[variant].apply {
        java.srcDir(kotlinSources)
        jniLibs.srcDir(jni)
    }
    tasks.matching { it.name == "pre${suffix}Build" }.configureEach {
        if (variant == "release") dependsOn(requireInternalSigning)
        dependsOn(bindings)
    }
}
