package com.localnotebook.android.data.update

/**
 * What the updater remembers between runs. The APK goes to the system installer, which never reports back: a
 * successful update restarts the app in the new version, and that launch is how success is noticed (the version
 * running is the one left pending). Pure on purpose, so the JVM tests cover it.
 */
object PendingUpdate {

    private const val UPDATED = "ok:"

    /** What a launch does with the version left pending by an earlier run. */
    sealed interface Launch {
        /** Nothing was pending. */
        data object Idle : Launch

        /** The pending version is the one running now: say so once. */
        data class Updated(val version: String) : Launch

        /** The installer was cancelled or refused the update in an earlier run: forget it. */
        data object Dropped : Launch
    }

    fun onLaunch(pending: String?, installed: String): Launch = when (pending) {
        null -> Launch.Idle
        installed -> Launch.Updated(pending)
        else -> Launch.Dropped
    }

    /** The stored form of the "updated to [version]" notice. */
    fun updatedNotice(version: String): String = UPDATED + version

    /**
     * The version of a stored "updated" notice. Anything else (the "fail:" and "aborted" notices that versions up to
     * 1.14.0 stored from their install session) is null: no current code produces them.
     */
    fun updatedVersion(notice: String?): String? =
        notice?.takeIf { it.startsWith(UPDATED) }?.removePrefix(UPDATED)?.takeIf { it.isNotBlank() }
}

/**
 * The handoff to the system installer, inside one run of the app. Once the installer screen is open, the app's
 * "installing" state ends as soon as the user is back in the app: if the update went through, the system restarted
 * the app instead; if not (cancelled, refused, or still installing in the background), the update card is idle again
 * and offers the update once more.
 */
class InstallHandoff {

    private var opened = false

    /** The system installer was started. */
    fun opened() {
        opened = true
    }

    /** The app is in the foreground again. True once after [opened]: the "installing" state must end now. */
    fun returned(): Boolean {
        val was = opened
        opened = false
        return was
    }
}
