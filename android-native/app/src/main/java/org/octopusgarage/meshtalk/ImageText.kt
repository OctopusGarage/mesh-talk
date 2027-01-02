package org.octopusgarage.meshtalk

import android.content.Context
import com.googlecode.tesseract.android.TessBaseAPI
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

// One native engine at a time, including while an old screen is closing.
// Only public model data is staged. Pixels and results remain in memory.
internal object ImageText {
    private val engine = Mutex()

    suspend fun recognize(app: Context, bytes: ByteArray, language: OcrLanguage): String? = engine.withLock {
        val root = app.cacheDir.resolve("photo-recognition")
        val models = root.resolve("tessdata")
        check(root.deleteRecursively())
        try {
            check(models.mkdirs())
            for (name in language.models.split('+')) {
                currentCoroutineContext().ensureActive()
                app.assets.open("tessdata/$name.traineddata").use { input ->
                    models.resolve("$name.traineddata").outputStream().use { input.copyTo(it) }
                }
            }
            currentCoroutineContext().ensureActive()
            val bitmap = AvatarImage.recognitionBitmap(bytes)
            try {
                val api = TessBaseAPI()
                try {
                    check(api.init(root.absolutePath, language.models))
                    currentCoroutineContext().ensureActive()
                    api.setImage(bitmap)
                    // Native recognition is synchronous. Let its owner recycle
                    // the engine even if the user locks during this call.
                    val text = api.getUTF8Text()
                    currentCoroutineContext().ensureActive()
                    recognizedText(text)
                } finally {
                    api.recycle()
                }
            } finally {
                bitmap.recycle()
            }
        } finally {
            root.deleteRecursively()
        }
    }
}
