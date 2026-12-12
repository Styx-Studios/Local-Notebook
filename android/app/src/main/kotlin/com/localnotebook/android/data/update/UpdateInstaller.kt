package com.localnotebook.android.data.update

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import androidx.core.content.FileProvider
import java.io.File

/**
 * Hands the downloaded APK to the system package installer: `ACTION_VIEW` on a `content://` URI of the app's own
 * (not exported) FileProvider, with a one-off read grant. The app opens no installer session of its own: the system
 * shows its confirmation screen and installs. Android only accepts the update when it is the same package signed with
 * the same certificate. The installer never reports back, so the file stays in the cache until a later start clears it
 * (see [clearDownloads]), and success is noticed by the new version at launch ([PendingUpdate]).
 */
object UpdateInstaller {

    const val APK_MIME = "application/vnd.android.package-archive"

    /** Must match the provider's `android:authorities` in the manifest (`${applicationId}.updates`). */
    fun authority(context: Context): String = context.packageName + AUTHORITY_SUFFIX

    const val AUTHORITY_SUFFIX = ".updates"

    /** Updater downloads (in the cache: the system may clear it, and the app clears it at the next start). */
    fun updatesDir(context: Context): File = File(context.cacheDir, "updates")

    fun clearDownloads(context: Context) {
        updatesDir(context).listFiles()?.forEach { it.delete() }
    }

    /** Is "install unknown apps" allowed for Local Notebook? Without it the system installer refuses the APK. */
    fun canInstall(context: Context): Boolean = context.packageManager.canRequestPackageInstalls()

    /** Opens the system installer on [apk]. Throws [UpdateException] (INSTALL) when that is not possible. */
    fun install(context: Context, apk: File) {
        val uri = try {
            FileProvider.getUriForFile(context, authority(context), apk)
        } catch (e: IllegalArgumentException) {
            // The file is outside the paths the provider shares (res/xml/update_paths.xml).
            throw UpdateException(UpdateFailure.INSTALL, cause = e)
        }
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
