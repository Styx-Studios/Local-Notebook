package com.localnotebook.android.data.update

import com.localnotebook.android.data.update.InstallHandoff.Companion.OPEN_TIMEOUT_MS
import com.localnotebook.android.data.update.InstallHandoff.Resume
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class InstallHandoffTest {

    private val now = 1_800_000_000_000L
    private val digest = "ab".repeat(32)

    private fun apk(version: String = "1.14.1", sha256: String = digest) =
        VerifiedApk(version, sha256, File("local-notebook-$version.apk"))

    @Test
    fun resume_comum_nao_faz_nada() {
        val h = InstallHandoff()
        assertEquals(Resume.Idle, h.resumed("1.14.1"))
        h.paused()
        assertEquals(Resume.Idle, h.resumed("1.14.1"))
    }

    @Test
    fun download_que_termina_em_primeiro_plano_abre_o_instalador_na_hora() {
        val h = InstallHandoff()
        h.resumed("1.14.1")
        assertTrue(h.deliverNow(apk()))
    }

    @Test
    fun download_que_termina_em_segundo_plano_espera_o_proximo_resume() {
        val h = InstallHandoff()
        h.resumed("1.14.1")
        h.paused()
        val a = apk()
        assertFalse(h.deliverNow(a))
        assertEquals(Resume.Deliver(a), h.resumed("1.14.1"))
        // Delivered once only.
        assertEquals(Resume.Idle, h.resumed("1.14.1"))
    }

    @Test
    fun entrega_adiada_de_outra_versao_e_descartada() {
        val h = InstallHandoff()
        val a = apk("1.14.1")
        assertFalse(h.deliverNow(a))
        // A newer release replaced the one on offer while the app was in the background.
        assertEquals(Resume.Drop(a), h.resumed("1.14.2"))
        assertEquals(Resume.Idle, h.resumed("1.14.2"))
        val b = apk("1.14.2")
        h.paused()
        assertFalse(h.deliverNow(b))
        assertEquals(Resume.Drop(b), h.resumed(null))
    }

    @Test
    fun antes_do_primeiro_resume_o_app_nao_esta_em_primeiro_plano() {
        val h = InstallHandoff()
        val a = apk()
        assertFalse(h.deliverNow(a))
        assertEquals(Resume.Deliver(a), h.resumed("1.14.1"))
    }

    @Test
    fun a_volta_do_instalador_encerra_o_instalando_uma_vez() {
        val h = InstallHandoff()
        h.resumed("1.14.1")
        h.opened(now)
        h.paused()
        assertEquals(Resume.EndInstalling, h.resumed("1.14.1"))
        assertEquals(Resume.Idle, h.resumed("1.14.1"))
    }

    @Test
    fun sem_pausa_o_instalando_expira_depois_do_prazo_uma_vez() {
        val h = InstallHandoff()
        h.resumed("1.14.1")
        h.opened(now)
        assertFalse(h.expired(now + OPEN_TIMEOUT_MS - 1))
        assertTrue(h.expired(now + OPEN_TIMEOUT_MS))
        assertFalse(h.expired(now + 2 * OPEN_TIMEOUT_MS))
        // Already ended: a later resume has nothing to end.
        assertEquals(Resume.Idle, h.resumed("1.14.1"))
    }

    @Test
    fun com_pausa_o_prazo_nao_vale_e_quem_encerra_e_a_volta() {
        val h = InstallHandoff()
        h.resumed("1.14.1")
        h.opened(now)
        h.paused()
        assertFalse(h.expired(now + OPEN_TIMEOUT_MS))
        assertEquals(Resume.EndInstalling, h.resumed("1.14.1"))
    }

    @Test
    fun cancelar_encerra_sem_entregar_nem_esperar_nada() {
        val h = InstallHandoff()
        h.resumed("1.14.1")
        h.opened(now)
        h.cancel()
        assertFalse(h.expired(now + OPEN_TIMEOUT_MS))
        h.paused()
        assertEquals(Resume.Idle, h.resumed("1.14.1"))
        // A delivery waiting for the app to come back is cancelled too.
        h.paused()
        assertFalse(h.deliverNow(apk()))
        h.cancel()
        assertEquals(Resume.Idle, h.resumed("1.14.1"))
    }

    @Test
    fun apk_verificado_e_reaproveitado_so_com_a_mesma_versao_e_o_mesmo_sha256() {
        val h = InstallHandoff()
        val a = apk("1.14.1")
        h.verified(a)
        assertEquals(a, h.reusable("1.14.1", digest))
        assertEquals(a, h.reusable("1.14.1", digest))
        assertNull(h.reusable("1.14.2", digest))
        // Same version re-published with another file.
        assertNull(h.reusable("1.14.1", "cd".repeat(32)))
        assertNull(h.reusable("1.14.1", null))
    }

    @Test
    fun falha_na_entrega_esquece_o_apk() {
        val h = InstallHandoff()
        val a = apk()
        h.verified(a)
        assertFalse(h.deliverNow(a))
        h.forget()
        assertNull(h.reusable(a.version, a.sha256))
        assertEquals(Resume.Idle, h.resumed("1.14.1"))
    }
}
