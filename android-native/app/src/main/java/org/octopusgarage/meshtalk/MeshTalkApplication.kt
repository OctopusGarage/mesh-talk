package org.octopusgarage.meshtalk

import android.app.Application
import android.system.Os

class MeshTalkApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        // Set the private spill directory before the first SQLCipher connection.
        // Only the disposable encrypted query pager uses temporary files.
        Os.setenv("SQLITE_TMPDIR", cacheDir.absolutePath, true)
        clearMessageNotification(this)
    }
}
