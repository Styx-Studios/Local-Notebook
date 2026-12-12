package com.localnotebook.android.data.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PendingUpdateTest {

    @Test
    fun sem_pendente_nao_faz_nada() {
        assertEquals(PendingUpdate.Launch.Idle, PendingUpdate.onLaunch(null, "1.14.1"))
    }

    @Test
    fun abrir_ja_na_versao_pendente_avisa_que_atualizou() {
        assertEquals(PendingUpdate.Launch.Updated("1.14.1"), PendingUpdate.onLaunch("1.14.1", "1.14.1"))
    }

    @Test
    fun abrir_em_outra_versao_descarta_o_pendente() {
        // Instalador cancelado ou recusado: o app reabriu na versão antiga.
        assertEquals(PendingUpdate.Launch.Dropped, PendingUpdate.onLaunch("1.14.1", "1.14.0"))
        // Atualizado depois por outro caminho (Obtainium, navegador) para uma versão mais nova.
        assertEquals(PendingUpdate.Launch.Dropped, PendingUpdate.onLaunch("1.14.1", "1.15.0"))
    }

    @Test
    fun o_aviso_de_atualizado_vai_e_volta() {
        assertEquals("1.14.1", PendingUpdate.updatedVersion(PendingUpdate.updatedNotice("1.14.1")))
    }

    @Test
    fun avisos_das_versoes_com_sessao_propria_nao_viram_aviso() {
        assertNull(PendingUpdate.updatedVersion(null))
        assertNull(PendingUpdate.updatedVersion("aborted"))
        assertNull(PendingUpdate.updatedVersion("fail:the installation did not complete"))
        assertNull(PendingUpdate.updatedVersion("ok:"))
        assertNull(PendingUpdate.updatedVersion("ok:  "))
    }

    @Test
    fun a_volta_ao_app_so_encerra_o_instalando_depois_de_abrir_o_instalador() {
        val handoff = InstallHandoff()
        // onResume comum (abrir o app, voltar de outro app, durante o download): nada muda.
        assertFalse(handoff.returned())
        handoff.opened()
        assertTrue(handoff.returned())
        // Uma vez só: os onResume seguintes não mexem em um download novo.
        assertFalse(handoff.returned())
    }
}
