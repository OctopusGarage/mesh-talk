package org.octopusgarage.meshtalk

import android.net.Uri
import androidx.compose.runtime.*
import uniffi.mesh_talk_mobile.GroupField
import uniffi.mesh_talk_mobile.GroupMetadata
import uniffi.mesh_talk_mobile.GroupUpdate
import uniffi.mesh_talk_mobile.PhoneIdentity

internal fun validAnnouncement(text: String) = text.isNotBlank() && '\u0000' !in text && text.toByteArray().size <= 4096

internal fun GroupMetadata.review(field: GroupField, content: String?) = GroupUpdate(
    group, accountId, deviceId, field,
    if (field == GroupField.COVER) cover?.revision else announcement?.revision,
    content,
)

internal fun GroupUpdate.current(info: GroupMetadata?): Boolean {
    if (info == null || !info.canEdit || info.queryPending) return false
    if (if (field == GroupField.COVER) info.coverPending else info.announcementPending) return false
    return this == info.review(field, content)
}

// A picker round trip may lock the participant. Retain only the identity,
// field revision and transient picker grant, never the current photo.
internal data class GroupPhotoRequest(
    val review: GroupUpdate,
    val uri: Uri? = null,
    val locked: Boolean = false,
)

internal class GroupPhotos(private val groups: GroupController) {
    private var pending: GroupPhotoRequest? = null
    val picking get() = pending != null
    var returned by mutableStateOf<GroupPhotoRequest?>(null)
        private set

    fun choose(info: GroupMetadata, launch: () -> Unit): Boolean {
        val base = info.review(GroupField.COVER, null)
        if (picking || !base.current(groups.view?.metadata)) return false
        pending = GroupPhotoRequest(base)
        return try {
            launch()
            true
        } catch (_: RuntimeException) {
            pending = null
            false
        }
    }

    fun dismiss() { returned = null }

    fun lock() {
        pending = pending?.copy(locked = true)
        dismiss()
    }

    fun receive(uri: Uri?, me: PhoneIdentity?) {
        pending = if (uri != null) pending?.copy(uri = uri) else null
        if (me != null) resume(me)
    }

    fun resume(me: PhoneIdentity) {
        val request = pending ?: return
        val base = request.review
        if (me.accountId != base.accountId || me.deviceId != base.deviceId) {
            pending = null
            return
        }
        if (request.uri == null) return
        pending = null
        if (groups.view == null && request.locked) groups.open(base.group)
        if (groups.view?.id == base.group) returned = request
    }
}
