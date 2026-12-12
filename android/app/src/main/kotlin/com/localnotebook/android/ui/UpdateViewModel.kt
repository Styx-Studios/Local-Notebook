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
import kotlinx.coroutines.Dispatchers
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

        /** O APK foi entregue ao instalador do sistema; termina quando o usuário volta ao app ([onResume]). */
        data class Installing(val version: String) : Progress
    }

    /** Aviso único (snackbar): a atualização entrou (na abertura seguinte) ou falhou antes de chegar ao sistema. */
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

    /** O instalador do sistema não responde ao app: a volta ao app encerra o "instalando". */
    private val handoff = InstallHandoff()

    init {
        viewModelScope.launch {
            settings.updatePrefs.collect { prefs -> applyPrefs(prefs) }
        }
        viewModelScope.launch {
            val prefs = settings.updatePrefs.first()
            when (val launch = PendingUpdate.onLaunch(prefs.pendingVersion, BuildConfig.VERSION_NAME)) {
                PendingUpdate.Launch.Idle -> Unit
                is PendingUpdate.Launch.Updated -> {
                    settings.setUpdatePending(null)
                    settings.setUpdateNotice(PendingUpdate.updatedNotice(launch.version))
                }
                PendingUpdate.Launch.Dropped -> settings.setUpdatePending(null)
            }
            // Aviso deixado pelas versões com sessão própria de instalação ("fail:", "aborted"): nada mais o produz.
            if (prefs.installNotice != null && PendingUpdate.updatedVersion(prefs.installNotice) == null) {
                settings.setUpdateNotice(null)
            }
            // O APK baixado numa execução anterior já foi lido pelo instalador (ou abandonado).
            withContext(Dispatchers.IO) { UpdateInstaller.clearDownloads(getApplication()) }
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
        // De volta do instalador do sistema: se a atualização tivesse entrado, o app teria sido reiniciado nela.
        // Cancelada, recusada ou ainda em curso no sistema: o cartão volta a oferecer a atualização.
        if (handoff.returned()) {
            _state.update { s -> if (s.progress is Progress.Installing) s.copy(progress = null) else s }
        }
        if (resumeAfterPermission) {
            resumeAfterPermission = false
            if (UpdateInstaller.canInstall(getApplication())) startUpdate()
        }
        viewModelScope.launch { maybeAutoCheck() }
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
            val dir = UpdateInstaller.updatesDir(app)
            val apk = File(dir, "local-notebook-${release.version}.apk")
            try {
                withContext(Dispatchers.IO) {
                    UpdateInstaller.clearDownloads(app)
                    UpdateNet.downloadApk(release, apk) { read, total ->
                        _state.update { it.copy(progress = Progress.Downloading(release.version, read, total)) }
                    }
                }
                _state.update { it.copy(progress = Progress.Installing(release.version)) }
                settings.setUpdateNotice(null)
                settings.setUpdatePending(release.version)
                // Na thread principal: abrir a tela do sistema e marcar a entrega acontecem antes de qualquer
                // onResume. O APK fica no cache: o instalador o lê depois que isto retorna.
                UpdateInstaller.install(app, apk)
                handoff.opened()
            } catch (e: UpdateException) {
                settings.setUpdatePending(null)
                _state.update { it.copy(progress = null, notice = Notice.Error(e.failure, e.code)) }
                withContext(Dispatchers.IO) { apk.delete() }
            }
        }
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
            _state.update { it.copy(notice = Notice.Error(UpdateFailure.INSTALL, 0)) }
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
