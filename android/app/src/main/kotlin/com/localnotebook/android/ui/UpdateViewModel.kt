package com.localnotebook.android.ui

import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.localnotebook.android.BuildConfig
import com.localnotebook.android.data.SettingsRepository
import com.localnotebook.android.data.UpdatePrefs
import com.localnotebook.android.data.update.AndroidRelease
import com.localnotebook.android.data.update.AppVersion
import com.localnotebook.android.data.update.InstallHandoff
import com.localnotebook.android.data.update.PendingUpdate
import com.localnotebook.android.data.update.ReleasePicker
import com.localnotebook.android.data.update.UpdateException
import com.localnotebook.android.data.update.UpdateFailure
import com.localnotebook.android.data.update.UpdateInstaller
import com.localnotebook.android.data.update.UpdateNet
import com.localnotebook.android.data.update.VerifiedApk
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/**
 * O atualizador opcional. Desligado por padrão: só há rede com a verificação automática ligada (no máximo uma
 * vez a cada 24 h, ao abrir/voltar ao app) ou no "verificar agora". Não lê nem grava nada do vault — por isso vive
 * num ViewModel à parte do [VaultViewModel] e funciona em qualquer tela.
 */
class UpdateViewModel(application: Application) : AndroidViewModel(application) {

    /** Resultado da última verificação. */
    sealed interface CheckStatus {
        data object Never : CheckStatus
        data object UpToDate : CheckStatus
        data class Available(val version: String) : CheckStatus
        data class Failed(val failure: UpdateFailure, val code: Int) : CheckStatus
    }

    /** O que está acontecendo com a atualização em si. */
    sealed interface Progress {
        data class Downloading(val version: String, val read: Long, val total: Long) : Progress

        /** The APK is verified and goes (or went) to the system installer; ends when the user is back ([onResume]). */
        data class Installing(val version: String) : Progress
    }

    /** One-off notice (snackbar): the update went in (seen at the next launch), or it failed before the system installer. */
    sealed interface Notice {
        data class Updated(val version: String) : Notice
        data class Error(val failure: UpdateFailure, val code: Int) : Notice
    }

    data class UiState(
        val autoCheck: Boolean = false,
        val checking: Boolean = false,
        val lastCheckAt: Long = 0L,
        val status: CheckStatus = CheckStatus.Never,
        val available: AndroidRelease? = null,
        val dismissedVersion: String? = null,
        val progress: Progress? = null,
        /** Falta liberar "instalar apps desconhecidos": a UI explica e leva à tela do sistema. */
        val needsInstallPermission: Boolean = false,
        val notice: Notice? = null,
    ) {
        val currentVersion: String get() = BuildConfig.VERSION_NAME

        /** O cartão no topo da lista: há versão nova não dispensada, ou a atualização está em curso. */
        val showBanner: Boolean get() = progress != null || (available != null && available.version != dismissedVersion)
    }

    private val settings = SettingsRepository(application)
    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state.asStateFlow()

    /** O usuário foi liberar a permissão de instalar; ao voltar com ela, a atualização segue sozinha. */
    private var resumeAfterPermission = false

    /** The system installer never reports back; this tracks foreground, the verified APK and the open installer. */
    private val handoff = InstallHandoff()

    /** Ends "installing" when the installer opened but the app never paused ([InstallHandoff.expired]). */
    private var installTimeout: Job? = null

    init {
        viewModelScope.launch {
            settings.updatePrefs.collect { prefs -> applyPrefs(prefs) }
        }
        viewModelScope.launch {
            val now = System.currentTimeMillis()
            settings.settleUpdateAtLaunch(BuildConfig.VERSION_NAME, now)
            // Recent downloads stay: the activity may be recreated while the system installer still reads one.
            withContext(Dispatchers.IO) { UpdateInstaller.clearStaleDownloads(getApplication(), now) }
        }
    }

    private fun applyPrefs(prefs: UpdatePrefs) {
        // Release guardada que não é mais nova que a instalada (o app já foi atualizado) não conta.
        val available = AndroidRelease.fromJson(prefs.availableJson)
            ?.takeIf { AppVersion.isNewer(it.version, BuildConfig.VERSION_NAME) }
        val status = when {
            available != null -> CheckStatus.Available(available.version)
            prefs.lastStatus == null -> CheckStatus.Never
            prefs.lastStatus.startsWith("error:") -> {
                val parts = prefs.lastStatus.split(':')
                val failure = UpdateFailure.entries.firstOrNull { it.name == parts.getOrNull(1) } ?: UpdateFailure.NETWORK
                CheckStatus.Failed(failure, parts.getOrNull(2)?.toIntOrNull() ?: 0)
            }
            else -> CheckStatus.UpToDate
        }
        val notice = PendingUpdate.updatedVersion(prefs.installNotice)?.let { Notice.Updated(it) }
        _state.update { s ->
            s.copy(
                autoCheck = prefs.autoCheck,
                lastCheckAt = prefs.lastCheckAt,
                status = status,
                available = available,
                dismissedVersion = prefs.dismissedVersion,
                notice = notice ?: s.notice.takeIf { it is Notice.Error },
            )
        }
    }

    fun setAutoCheck(enabled: Boolean) {
        viewModelScope.launch {
            settings.setUpdateAuto(enabled)
            if (enabled) maybeAutoCheck()
        }
    }

    /** Ao abrir ou voltar ao app: verifica se a automática está ligada e já passaram 24 h. */
    fun onResume() {
        when (val resume = handoff.resumed(_state.value.available?.version)) {
            InstallHandoff.Resume.Idle -> Unit
            // Back from the system installer. Had the update gone in, the system would have stopped the app (the next
            // launch is already the new version); cancelled, refused or still installing: the card offers it again.
            InstallHandoff.Resume.EndInstalling -> endInstalling()
            // The download ended while the app was in the background: open the installer now that it is in front.
            is InstallHandoff.Resume.Deliver -> viewModelScope.launch { handOver(resume.apk) }
            // The release on offer changed while the delivery waited: it is not handed over.
            is InstallHandoff.Resume.Drop -> {
                endInstalling()
                viewModelScope.launch { settings.setUpdatePending(null) }
            }
        }
        if (resumeAfterPermission) {
            resumeAfterPermission = false
            if (UpdateInstaller.canInstall(getApplication())) startUpdate()
        }
        viewModelScope.launch { maybeAutoCheck() }
    }

    fun onPause() {
        handoff.paused()
    }

    /** "Cancel" on the card while installing: for setups where the app never pauses (split screen, some installers). */
    fun cancelInstall() {
        handoff.cancel()
        endInstalling()
    }

    private fun endInstalling() {
        installTimeout?.cancel()
        installTimeout = null
        _state.update { s -> if (s.progress is Progress.Installing) s.copy(progress = null) else s }
    }

    private suspend fun maybeAutoCheck() {
        val prefs = settings.updatePrefs.first()
        if (!prefs.autoCheck) return
        val now = System.currentTimeMillis()
        // Relógio que voltou no tempo também libera a verificação.
        if (prefs.lastCheckAt in (now - AUTO_INTERVAL_MS + 1)..now) return
        check()
    }

    fun checkNow() {
        viewModelScope.launch { check() }
    }

    private suspend fun check() {
        if (_state.value.checking) return
        _state.update { it.copy(checking = true) }
        val now = System.currentTimeMillis()
        try {
            val latest = withContext(Dispatchers.IO) { UpdateNet.fetchLatest() }
            val newer = withContext(Dispatchers.Default) { ReleasePicker.newerThan(latest.json, latest.repo, BuildConfig.VERSION_NAME) }
            settings.setUpdateCheckResult(now, if (newer != null) "available" else "uptodate", newer?.toJson())
        } catch (e: UpdateException) {
            settings.setUpdateCheckResult(now, "error:${e.failure.name}:${e.code}", null)
        } finally {
            _state.update { it.copy(checking = false) }
        }
    }

    fun dismissBanner() {
        val version = _state.value.available?.version ?: return
        viewModelScope.launch { settings.setUpdateDismissed(version) }
    }

    /** Baixa e instala a versão achada. Sem a permissão de instalar, pede antes (ver [openInstallPermission]). */
    fun startUpdate() {
        val release = _state.value.available ?: return
        if (_state.value.progress != null) return
        val app = getApplication<Application>()
        if (!UpdateInstaller.canInstall(app)) {
            _state.update { it.copy(needsInstallPermission = true) }
            return
        }
        _state.update { it.copy(progress = Progress.Downloading(release.version, 0, release.apkSize), notice = null) }
        viewModelScope.launch {
            val file = File(UpdateInstaller.updatesDir(app), "local-notebook-${release.version}.apk")
            val apk = try {
                // Already verified in this run for the same version and digest (e.g. the installer was cancelled).
                val known = handoff.reusable(release.version, release.sha256)
                    ?.takeIf { withContext(Dispatchers.IO) { it.file.isFile } }
                known ?: download(release, file).also { handoff.verified(it) }
            } catch (e: UpdateException) {
                failed(e, file)
                return@launch
            }
            _state.update { it.copy(progress = Progress.Installing(release.version)) }
            settings.setUpdateNotice(null)
            settings.setUpdatePending(release.version)
            handOver(apk)
        }
    }

    private suspend fun download(release: AndroidRelease, file: File): VerifiedApk {
        // Without a published SHA-256 there is nothing to check the file against: no download (UpdateNet agrees).
        val sha256 = release.sha256 ?: throw UpdateException(UpdateFailure.DIGEST)
        withContext(Dispatchers.IO) {
            UpdateInstaller.clearDownloads(getApplication<Application>())
            UpdateNet.downloadApk(release, file) { read, total ->
                _state.update { it.copy(progress = Progress.Downloading(release.version, read, total)) }
            }
        }
        return VerifiedApk(release.version, sha256, file)
    }

    /**
     * Opens the system installer on [apk] if the app is in front; otherwise the next [onResume] calls this again.
     * The APK stays in the cache for the installer, dated now so the stale-download rule counts from the handoff.
     */
    private suspend fun handOver(apk: VerifiedApk) {
        val app = getApplication<Application>()
        try {
            val uri = withContext(Dispatchers.IO) {
                // Best effort: if the date cannot be set, the file is only cleared sooner, at a later launch.
                apk.file.setLastModified(System.currentTimeMillis())
                UpdateInstaller.contentUri(app, apk.file)
            }
            // Back on the main thread: the foreground check and the installer start happen with no onPause between.
            if (!handoff.deliverNow(apk)) return
            UpdateInstaller.open(app, uri)
            handoff.opened(System.currentTimeMillis())
            watchInstallTimeout()
        } catch (e: UpdateException) {
            failed(e, apk.file)
        }
    }

    private fun watchInstallTimeout() {
        installTimeout?.cancel()
        installTimeout = viewModelScope.launch {
            delay(InstallHandoff.OPEN_TIMEOUT_MS)
            if (handoff.expired(System.currentTimeMillis())) endInstalling()
        }
    }

    private suspend fun failed(e: UpdateException, file: File) {
        handoff.forget()
        settings.setUpdatePending(null)
        _state.update { it.copy(progress = null, notice = Notice.Error(e.failure, e.code)) }
        withContext(Dispatchers.IO) { file.delete() }
    }

    /** Abre "instalar apps desconhecidos" do Local Notebook; ao voltar com a permissão, a atualização continua. */
    fun openInstallPermission(context: Context) {
        _state.update { it.copy(needsInstallPermission = false) }
        resumeAfterPermission = true
        val intent = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + context.packageName))
        try {
            context.startActivity(intent)
        } catch (_: RuntimeException) {
            resumeAfterPermission = false
            _state.update { it.copy(notice = Notice.Error(UpdateFailure.SETTINGS, 0)) }
        }
    }

    fun dismissInstallPermission() {
        _state.update { it.copy(needsInstallPermission = false) }
    }

    fun consumeNotice() {
        val had = _state.value.notice
        _state.update { it.copy(notice = null) }
        if (had != null && had !is Notice.Error) viewModelScope.launch { settings.setUpdateNotice(null) }
    }

    private companion object {
        const val AUTO_INTERVAL_MS = 24L * 60 * 60 * 1000
    }
}
