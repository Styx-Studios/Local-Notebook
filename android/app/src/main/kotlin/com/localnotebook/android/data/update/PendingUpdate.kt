package com.localnotebook.android.data.update

import java.io.File

/**
 * What the updater remembers between runs. The APK goes to the system installer, which never reports back: when the
 * update goes through, the system stops the app, and the next launch is already the new version. That launch is how
 * success is noticed (the version running is the one left pending). Pure on purpose, so the JVM tests cover it.
 */
object PendingUpdate {

    private const val UPDATED = "ok:"

    /** A pending version older than this is given up: the installer was cancelled or refused it long ago. */
    const val PENDING_MAX_AGE_MS = 60L * 60 * 1000

    /** Downloads younger than this survive a launch: the system installer may still be reading one. */
    const val DOWNLOAD_KEEP_MS = 10L * 60 * 1000

    /** What a launch does to the stored notice. */
    sealed interface NoticeEdit {
        data object Keep : NoticeEdit
        data object Clear : NoticeEdit
        data class Set(val value: String) : NoticeEdit
    }

    /** What a launch does to the stored update state; applied in one write. */
    data class LaunchPlan(val clearPending: Boolean, val notice: NoticeEdit)

    /**
     * Decides, from the state stored by earlier runs, what this launch keeps. The pending version stays while the
     * installer may still be open (the activity can be recreated meanwhile): it is given up only when the installed
     * version is newer, or when it is older than [PENDING_MAX_AGE_MS] (or has no valid time).
     */
    fun onLaunch(pending: String?, pendingAt: Long, notice: String?, installed: String, now: Long): LaunchPlan {
        if (pending != null && pending == installed) {
            return LaunchPlan(clearPending = true, notice = NoticeEdit.Set(updatedNotice(installed)))
        }
        val age = now - pendingAt
        val givenUp = pending != null &&
            (AppVersion.isNewer(installed, pending) || pendingAt <= 0L || age !in 0L..PENDING_MAX_AGE_MS)
        // The "fail:" and "aborted" notices that versions up to 1.14.0 stored from their own install session: nothing
        // produces them any more.
        val legacy = notice != null && updatedVersion(notice) == null
        return LaunchPlan(clearPending = givenUp, notice = if (legacy) NoticeEdit.Clear else NoticeEdit.Keep)
    }

    /** The stored form of the "updated to [version]" notice. */
    fun updatedNotice(version: String): String = UPDATED + version

    /** The version of a stored "updated" notice; any other stored value is null. */
    fun updatedVersion(notice: String?): String? =
        notice?.takeIf { it.startsWith(UPDATED) }?.removePrefix(UPDATED)?.takeIf { it.isNotBlank() }

    /** A download that a launch may delete: older than [DOWNLOAD_KEEP_MS], or dated in the future (clock moved back). */
    fun isStaleDownload(modifiedAt: Long, now: Long): Boolean = (now - modifiedAt) !in 0L..DOWNLOAD_KEEP_MS
}

/** An APK whose SHA-256 matched [sha256], the digest published for [version]. */
data class VerifiedApk(val version: String, val sha256: String, val file: File)

/**
 * The handoff to the system installer, inside one run of the app. Pure state (no disk, no clock of its own), so the
 * JVM tests cover it.
 *
 * - The installer screen can only be opened while the app is in front: Android 10+ silently ignores activity starts
 *   from the background. A download that ends with the app in the background waits for the next resume, and is
 *   dropped then if the release on offer changed meanwhile.
 * - A verified APK is reused for the same version and digest (e.g. after the installer was cancelled) instead of
 *   downloading it again; the caller still checks that the file is on disk.
 * - Once the installer is open, the "installing" state ends as soon as the user is back in the app: if the update
 *   had gone through, the system would have stopped the app; otherwise (cancelled, refused, or still installing in
 *   the background) the update card offers the update again. Some setups never pause the app (split screen, an
 *   installer that opens beside it): there the state ends [OPEN_TIMEOUT_MS] after the start ([expired]), or when
 *   the user cancels it ([cancel]).
 */
class InstallHandoff {

    /** What [resumed] asks the caller to do. */
    sealed interface Resume {
        data object Idle : Resume
        data object EndInstalling : Resume
        data class Deliver(val apk: VerifiedApk) : Resume

        /** A delivery that waited for the app to come back, for a release no longer on offer: end "installing". */
        data class Drop(val apk: VerifiedApk) : Resume
    }

    private var foreground = false
    private var openedAt: Long? = null
    private var pausedSinceOpen = false
    private var waiting: VerifiedApk? = null
    private var verified: VerifiedApk? = null

    fun verified(apk: VerifiedApk) {
        verified = apk
    }

    /** The verified APK for this [version] and [sha256] (the release on offer now), if there is one. */
    fun reusable(version: String, sha256: String?): VerifiedApk? =
        verified?.takeIf { sha256 != null && it.version == version && it.sha256 == sha256 }

    /** The verified APK is no longer usable (the handoff failed). */
    fun forget() {
        verified = null
        waiting = null
    }

    /** True: open the installer now. False: the app is in the background; [resumed] hands [apk] back later. */
    fun deliverNow(apk: VerifiedApk): Boolean {
        if (foreground) return true
        waiting = apk
        return false
    }

    /** The system installer was started at [now]. */
    fun opened(now: Long) {
        openedAt = now
        pausedSinceOpen = false
    }

    fun paused() {
        foreground = false
        if (openedAt != null) pausedSinceOpen = true
    }

    /**
     * The app is in front again. [offered] is the version of the release on offer now: a delivery that waited is
     * only handed over for that same version.
     */
    fun resumed(offered: String?): Resume {
        foreground = true
        val apk = waiting
        if (apk != null) {
            waiting = null
            return if (apk.version == offered) Resume.Deliver(apk) else Resume.Drop(apk)
        }
        if (openedAt != null) {
            openedAt = null
            return Resume.EndInstalling
        }
        return Resume.Idle
    }

    /** True once when the installer was started [OPEN_TIMEOUT_MS] ago or more and the app never paused since. */
    fun expired(now: Long): Boolean {
        val at = openedAt ?: return false
        if (pausedSinceOpen || now - at < OPEN_TIMEOUT_MS) return false
        openedAt = null
        return true
    }

    /** The user ended "installing" by hand: nothing is delivered or awaited any more. */
    fun cancel() {
        openedAt = null
        waiting = null
    }

    companion object {
        const val OPEN_TIMEOUT_MS = 30_000L
    }
}
