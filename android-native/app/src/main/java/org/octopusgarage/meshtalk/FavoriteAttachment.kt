package org.octopusgarage.meshtalk

import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import uniffi.mesh_talk_mobile.AttachmentStatus
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.MobileTransfer

// The OS document picker can outlive a screen or an unlock. Resolve
// the same source before review, when returning, and before copying.
internal fun AttachmentTarget.status(owner: MobileSession): AttachmentStatus =
    if (favorite == null) owner.attachmentStatus(conversation, checkNotNull(message))
    else owner.favoriteAttachmentStatus(favorite)

internal fun AttachmentTarget.export(owner: MobileSession): MobileTransfer =
    if (favorite == null) owner.exportFile(conversation, checkNotNull(message))
    else owner.exportFavoriteFile(favorite)

internal suspend fun AttachmentTarget.preview(owner: MobileSession): ByteArray {
    if (favorite == null) return owner.attachmentPreview(conversation, checkNotNull(message))
    val image = checkNotNull(card)
    require(image.media && image.mime.startsWith("image/") && image.size in 1uL..8_388_608uL)
    val bytes = ByteArray(image.size.toInt())
    export(owner).use { stream ->
        var offset = 0
        while (offset < bytes.size) {
            currentCoroutineContext().ensureActive()
            val chunk = stream.readChunk()
            check(chunk.isNotEmpty() && chunk.size <= bytes.size - offset)
            chunk.copyInto(bytes, offset)
            offset += chunk.size
        }
        check(stream.readChunk().isEmpty())
    }
    return bytes
}
