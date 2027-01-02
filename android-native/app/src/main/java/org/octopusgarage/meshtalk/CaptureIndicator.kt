package org.octopusgarage.meshtalk

import android.app.Activity
import android.app.ActivityOptions
import android.app.PictureInPictureParams
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.util.Rational
import android.view.Gravity
import android.view.WindowManager
import android.widget.TextView

// The system may switch straight to the chosen app before it returns
// the grant to the calling activity. Establish a visible, independent
// window first. This activity owns no profile, permission or media.
@android.annotation.TargetApi(34)
class CaptureIndicator : Activity() {
    private val owner get() = (application as MeshTalkApplication).screenShare
    private var ticket: String? = null

    internal companion object {
        private const val KEY = "projection_attempt"

        fun open(activity: MainActivity, ticket: String): Boolean {
            if (!activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE))
                return false
            val params = PictureInPictureParams.Builder().setAspectRatio(Rational(16, 9)).build()
            val intent = Intent(activity, CaptureIndicator::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NO_USER_ACTION).putExtra(KEY, ticket)
            return try {
                activity.startActivity(intent, ActivityOptions.makeLaunchIntoPip(params).toBundle())
                true
            } catch (_: RuntimeException) { false }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        val key = intent.getStringExtra(KEY)
        if (key == null || owner?.key != key) return finish()
        ticket = key
        setContentView(TextView(this).apply {
            gravity = Gravity.CENTER
            text = getString(R.string.share_return)
            setOnClickListener {
                if (owner?.key == key) startActivity(Intent(this@CaptureIndicator, MainActivity::class.java)
                    .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP))
            }
        })
    }

    override fun onStart() {
        super.onStart()
        val key = ticket ?: return
        if (owner?.windowStarted(key, ::finish) != true) finish()
    }

    override fun onStop() {
        ticket?.let { owner?.windowStopped(it) }
        super.onStop()
    }
}
