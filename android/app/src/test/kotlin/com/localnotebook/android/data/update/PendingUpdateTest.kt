package com.localnotebook.android.data.update

import com.localnotebook.android.data.update.PendingUpdate.LaunchPlan
import com.localnotebook.android.data.update.PendingUpdate.NoticeEdit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PendingUpdateTest {

    private val now = 1_800_000_000_000L
    private val minute = 60_000L

    private fun launch(pending: String?, at: Long = now - minute, notice: String? = null, installed: String = "1.14.0") =
        PendingUpdate.onLaunch(pending, at, notice, installed, now)

    @Test
    fun sem_pendente_nem_aviso_nao_mexe_em_nada() {
        assertEquals(LaunchPlan(clearPending = false, notice = NoticeEdit.Keep), launch(null))
    }

    @Test
    fun abrir_ja_na_versao_pendente_grava_o_aviso_de_atualizado() {
        val plan = launch("1.14.1", installed = "1.14.1")
        assertEquals(LaunchPlan(clearPending = true, notice = NoticeEdit.Set("ok:1.14.1")), plan)
    }

    @Test
    fun aviso_velho_no_armazenamento_nao_apaga_o_aviso_novo() {
        // The bug of the first version: clearing the legacy notice after writing "ok:X" erased it.
        val plan = launch("1.14.1", notice = "fail:the installation did not complete", installed = "1.14.1")
        assertEquals(NoticeEdit.Set("ok:1.14.1"), plan.notice)
    }

    @Test
    fun pendente_recente_fica_enquanto_o_instalador_pode_estar_aberto() {
        // Activity recreated with the installer still open: the pending version must survive.
        assertFalse(launch("1.14.1", at = now - 5 * minute).clearPending)
        assertFalse(launch("1.14.1", at = now - 59 * minute).clearPending)
    }

    @Test
    fun pendente_velho_ou_sem_hora_valida_e_descartado() {
        assertTrue(launch("1.14.1", at = now - 61 * minute).clearPending)
        // Stored by a version without the timestamp.
        assertTrue(launch("1.14.1", at = 0L).clearPending)
        // Clock moved back after the handoff.
        assertTrue(launch("1.14.1", at = now + minute).clearPending)
    }

    @Test
    fun instalada_mais_nova_que_a_pendente_descarta_na_hora() {
        // Updated meanwhile by another path (Obtainium, browser).
        assertTrue(launch("1.14.1", at = now - minute, installed = "1.15.0").clearPending)
    }

    @Test
    fun aviso_das_versoes_com_sessao_propria_e_apagado_e_o_de_atualizado_fica() {
        assertEquals(NoticeEdit.Clear, launch(null, notice = "aborted").notice)
        assertEquals(NoticeEdit.Clear, launch(null, notice = "fail:x").notice)
        assertEquals(NoticeEdit.Keep, launch(null, notice = "ok:1.14.0").notice)
    }

    @Test
    fun o_aviso_de_atualizado_vai_e_volta() {
        assertEquals("1.14.1", PendingUpdate.updatedVersion(PendingUpdate.updatedNotice("1.14.1")))
        assertNull(PendingUpdate.updatedVersion(null))
        assertNull(PendingUpdate.updatedVersion("aborted"))
        assertNull(PendingUpdate.updatedVersion("ok:"))
        assertNull(PendingUpdate.updatedVersion("ok:  "))
    }

    @Test
    fun so_downloads_com_mais_de_alguns_minutos_sao_limpos() {
        assertFalse(PendingUpdate.isStaleDownload(now - minute, now))
        assertFalse(PendingUpdate.isStaleDownload(now - PendingUpdate.DOWNLOAD_KEEP_MS, now))
        assertTrue(PendingUpdate.isStaleDownload(now - PendingUpdate.DOWNLOAD_KEEP_MS - 1, now))
        assertTrue(PendingUpdate.isStaleDownload(now + minute, now))
    }
}
