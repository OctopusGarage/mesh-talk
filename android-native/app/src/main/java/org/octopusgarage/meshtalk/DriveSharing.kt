package org.octopusgarage.meshtalk

import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.*

internal sealed interface DrivePane {
    data class Network(val peers: DrivePeers?, val offset: UInt) : DrivePane
    data class Published(val page: PersonalDrive, val offset: UInt) : DrivePane
    data class Remote(val peer: DrivePeer, val page: SharedDrivePage, val offset: UInt) : DrivePane
    data class Details(val file: DriveItem, val page: DriveAccess, val offset: UInt, val published: Boolean) : DrivePane
    data class Readers(
        val details: Details,
        val groups: Boolean,
        val targets: List<DriveAudience>,
        val cursor: String?,
        val next: String?,
    ) : DrivePane
}

internal data class DriveAudience(val id: String, val name: String)

internal class DriveSharing(private val drive: DriveController, private val io: CoroutineDispatcher) {
    private var pending: DriveRead? = null

    fun cancel() {
        pending?.cancel()
        pending = null
    }

    private fun show(action: (MobileSession) -> DrivePane) = drive.run(R.string.drive_read_failed) { owner, state ->
        withContext(io) { state.copy(pane = action(owner), serving = owner.driveSharing()) }
    }

    fun network(offset: UInt = 0u) = show { owner ->
        val peers = try {
            owner.drivePeers(offset)
        } catch (_: MobileException.Network) {
            null
        }
        DrivePane.Network(peers, offset)
    }

    fun published(offset: UInt = 0u) = show { DrivePane.Published(it.driveShares(offset), offset) }

    fun details(file: DriveItem, offset: UInt = 0u, published: Boolean = false) = show {
        DrivePane.Details(file, it.driveAccess(file.key(), offset), offset, published)
    }

    fun serving(enabled: Boolean) = drive.run(R.string.drive_read_failed) { owner, state ->
        withContext(io) {
            owner.setDriveSharing(enabled)
            state.copy(serving = owner.driveSharing())
        }
    }

    fun readers(details: DrivePane.Details, groups: Boolean = false, first: String? = null) = show { owner ->
        val page = if (groups) {
            val result = owner.groups(first)
            val eligible = result.items.filter {
                it.temporary == null && (it.role == GroupRole.OWNER || it.role == GroupRole.MEMBER)
            }
            eligible.map { DriveAudience(it.id, it.name) } to result.next
        } else {
            val result = owner.contactTargets(first)
            result.people.filter { it.nearby || it.hasHistory }.map { DriveAudience(it.accountId, it.name) } to result.next
        }
        DrivePane.Readers(details, groups, page.first, first, page.second)
    }

    fun grant(file: DriveItem, target: String, days: Int) = drive.run { owner, state ->
        val current = state.pane as DrivePane.Readers
        check(current.details.file == file)
        withContext(io) {
            owner.grantDriveAccess(file.key(), target, days.toUShort())
            try {
                state.copy(pane = current.details.copy(page = owner.driveAccess(file.key(), 0u), offset = 0u),
                    serving = owner.driveSharing(), notice = R.string.drive_changed)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                state.copy(pane = null, page = null, error = R.string.drive_refresh_error)
            }
        }
    }

    fun revoke(file: DriveItem, grant: DriveGrant?) = drive.run { owner, state ->
        check((state.pane as DrivePane.Details).file == file)
        withContext(io) { owner.revokeDriveAccess(file.key(), grant) }
        // Removing access advances the file revision. Drop every stale action.
        drive.reloaded(owner, state, R.string.drive_changed)
    }

    fun remote(peer: DrivePeer, offset: UInt = 0u, save: SharedDriveFile? = null) =
        drive.run(R.string.drive_read_failed) { owner, state ->
            if (save != null) {
                val selected = state.pane as DrivePane.Remote
                check(selected.peer == peer && selected.offset == offset && save in selected.page.files)
            }
            // Always retain the handle until cleanup, even if the screen
            // closes while the profile dispatcher is preparing the request.
            val task = withContext(NonCancellable) { withContext(io) { owner.beginDriveRead(peer, offset, save) } }
            try {
                currentCoroutineContext().ensureActive()
                pending = task
                withContext(Dispatchers.IO) { task.waitForReply() }
                val result = withContext(io) { owner.finishDriveRead(task) }
                state.copy(pane = DrivePane.Remote(peer, result, offset),
                    notice = if (save == null) null else R.string.drive_saved)
            } finally {
                if (pending === task) pending = null
                task.cancel()
                withContext(NonCancellable + Dispatchers.IO) { task.close() }
            }
        }

    fun back(pane: DrivePane) {
        when (pane) {
            is DrivePane.Readers -> details(pane.details.file, pane.details.offset, pane.details.published)
            is DrivePane.Remote, is DrivePane.Published -> network()
            is DrivePane.Details -> if (pane.published) published() else drive.returnToFiles()
            is DrivePane.Network -> drive.returnToFiles()
        }
    }

    fun refresh(pane: DrivePane) {
        when (pane) {
            is DrivePane.Readers -> readers(pane.details, pane.groups, pane.cursor)
            is DrivePane.Remote -> remote(pane.peer, pane.offset)
            is DrivePane.Published -> published(pane.offset)
            is DrivePane.Details -> details(pane.file, pane.offset, pane.published)
            is DrivePane.Network -> network(pane.offset)
        }
    }
}
