package com.localnotebook.android.data.update

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.content.FileProvider
import java.io.File

/**
 * Hands the downloaded APK to the system package installer: `ACTION_VIEW` on a `content://` URI of the app's own
 * (not exported) FileProvider, with a one-off read grant. The app opens no installer session of its own: the system
 * shows its confirmation screen and installs. Android only accepts the update when it is the same package signed with
 * the same certificate. The installer never reports back: the file stays in the cache until a later launch finds it
 * stale ([PendingUpdate.isStaleDownload]), and success is noticed by the new version at launch ([PendingUpdate]).
 */
object UpdateInstaller {

    const val APK_MIME = "application/vnd.android.package-archive"

    /** Must match the provider's `android:authorities` in the manifest (`${applicationId}.updates`). */
    const val AUTHORITY_SUFFIX = ".updates"

    /** Folder of the downloads inside the cache; must match the `cache-path` in `res/xml/update_paths.xml`. */
    const val UPDATES_DIR = "updates"

    fun authority(context: Context): String = context.packageName + AUTHORITY_SUFFIX

    /** Updater downloads (in the cache: the system may clear it, and a later launch clears what is stale). */
    fun updatesDir(context: Context): File = File(context.cacheDir, UPDATES_DIR)

    /** Deletes every download (before a new one). */
    fun clearDownloads(context: Context) {
        updatesDir(context).listFiles()?.forEach { it.delete() }
    }

    /** Deletes the downloads the system installer can no longer be reading (see [PendingUpdate.isStaleDownload]). */
    fun clearStaleDownloads(context: Context, now: Long) {
        updatesDir(context).listFiles()
            ?.filter { PendingUpdate.isStaleDownload(it.lastModified(), now) }
            ?.forEach { it.delete() }
    }

    /** Is "install unknown apps" allowed for Local Notebook? Without it the system installer refuses the APK. */
    fun canInstall(context: Context): Boolean = context.packageManager.canRequestPackageInstalls()

    /**
     * The `content://` URI of [apk] for the system installer. Disk work (the provider resolves canonical paths): call
     * it off the main thread. Throws [UpdateException] (INSTALL) when the file is outside the shared folder.
     */
    fun contentUri(context: Context, apk: File): Uri = try {
        FileProvider.getUriForFile(context, authority(context), apk)
    } catch (e: IllegalArgumentException) {
        // The file is outside the paths the provider shares (res/xml/update_paths.xml).
        throw UpdateException(UpdateFailure.INSTALL, cause = e)
    }

    /**
     * Opens the system installer on [uri] (from [contentUri]). Call it on the main thread and only with the app in
     * front (Android 10+ ignores background starts without an error). Throws [UpdateException] (INSTALL) when the
     * installer cannot be opened.
     */
    fun open(context: Context, uri: Uri) {
        val intent = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, APK_MIME)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        try {
            context.startActivity(intent)
        } catch (e: ActivityNotFoundException) {
            throw UpdateException(UpdateFailure.INSTALL, cause = e)
        } catch (e: SecurityException) {
            throw UpdateException(UpdateFailure.INSTALL, cause = e)
        }
    }
}
