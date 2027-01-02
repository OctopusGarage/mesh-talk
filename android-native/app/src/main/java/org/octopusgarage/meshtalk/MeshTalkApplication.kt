package org.octopusgarage.meshtalk

import android.app.Application
import android.system.Os

class MeshTalkApplication : Application() {
    // Main-thread handoff to the same-process, non-exported service.
    internal var liveMessaging: LiveMessaging? = null
    internal lateinit var cameraFiles: CameraFiles
        private set

    override fun onCreate() {
        super.onCreate()
        // Set the private spill directory before the first SQLCipher connection.
        // Only the disposable encrypted query pager uses temporary files.
        Os.setenv("SQLITE_TMPDIR", cacheDir.absolutePath, true)
        cameraFiles = CameraFiles(this)
        clearMessageNotification(this)
        clearCallNotification(this)
    }
}
