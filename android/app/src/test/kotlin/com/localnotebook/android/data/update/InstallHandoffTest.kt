package com.localnotebook.android.data.update

import com.localnotebook.android.data.update.InstallHandoff.Resume
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class InstallHandoffTest {

    private fun apk(version: String = "1.14.1"): VerifiedApk {
        val file = File.createTempFile("local-notebook-", ".apk")
        file.deleteOnExit()
        return VerifiedApk(version, file)
    }

    @Test
    fun resume_comum_nao_faz_nada() {
        val h = InstallHandoff()
        assertEquals(Resume.Idle, h.resumed())
        h.paused()
        assertEquals(Resume.Idle, h.resumed())
    }

    @Test
    fun download_que_termina_em_primeiro_plano_abre_o_instalador_na_hora() {
        val h = InstallHandoff()
        h.resumed()
        assertTrue(h.deliverNow(apk()))
    }

    @Test
    fun download_que_termina_em_segundo_plano_espera_o_proximo_resume() {
        val h = InstallHandoff()
        h.resumed()
        h.paused()
        val a = apk()
        assertFalse(h.deliverNow(a))
        assertEquals(Resume.Deliver(a), h.resumed())
        // Delivered once only.
        assertEquals(Resume.Idle, h.resumed())
    }

    @Test
    fun antes_do_primeiro_resume_o_app_nao_esta_em_primeiro_plano() {
        val h = InstallHandoff()
        val a = apk()
        assertFalse(h.deliverNow(a))
        assertEquals(Resume.Deliver(a), h.resumed())
    }

    @Test
    fun a_volta_do_instalador_encerra_o_instalando_uma_vez() {
        val h = InstallHandoff()
        h.resumed()
        h.opened()
        h.paused()
        assertEquals(Resume.EndInstalling, h.resumed())
        assertEquals(Resume.Idle, h.resumed())
    }

    @Test
    fun apk_verificado_e_reaproveitado_so_para_a_mesma_versao_e_se_ainda_existe() {
        val h = InstallHandoff()
        val a = apk("1.14.1")
        h.verified(a)
        assertEquals(a, h.reusable("1.14.1"))
        assertNull(h.reusable("1.14.2"))
        assertTrue(a.file.delete())
        assertNull(h.reusable("1.14.1"))
    }

    @Test
    fun falha_na_entrega_esquece_o_apk() {
        val h = InstallHandoff()
        val a = apk()
        h.verified(a)
        assertFalse(h.deliverNow(a))
        h.forget()
        assertNull(h.reusable(a.version))
        assertEquals(Resume.Idle, h.resumed())
    }
}
