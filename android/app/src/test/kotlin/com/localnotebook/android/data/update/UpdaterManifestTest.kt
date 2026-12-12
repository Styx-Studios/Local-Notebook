package com.localnotebook.android.data.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

/**
 * The updater must hand the APK to the system installer and never open an installer session of its own: with its
 * own `PackageInstaller` session and status receiver, Play Protect's cloud scan flagged the app as
 * POTENTIALLY_UNWANTED (2026-12-12). These checks read the sources (unit tests run in `android/app`).
 */
class UpdaterManifestTest {

    private val main = File("src/main")
    private val androidNs = "http://schemas.android.com/apk/res/android"

    private fun xml(path: String): Element {
        val factory = DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }
        return factory.newDocumentBuilder().parse(File(main, path)).documentElement
    }

    private fun Element.children(tag: String): List<Element> {
        val nodes = getElementsByTagName(tag)
        return (0 until nodes.length).map { nodes.item(it) as Element }
    }

    @Test
    fun o_provider_do_atualizador_e_privado_e_bate_com_o_codigo() {
        val providers = xml("AndroidManifest.xml").children("provider")
            .filter { it.getAttributeNS(androidNs, "name") == "androidx.core.content.FileProvider" }
        assertEquals(1, providers.size)
        val provider = providers.single()
        assertEquals("false", provider.getAttributeNS(androidNs, "exported"))
        assertEquals("true", provider.getAttributeNS(androidNs, "grantUriPermissions"))
        assertEquals("\${applicationId}" + UpdateInstaller.AUTHORITY_SUFFIX, provider.getAttributeNS(androidNs, "authorities"))
        val meta = provider.children("meta-data").single()
        assertEquals("@xml/update_paths", meta.getAttributeNS(androidNs, "resource"))
    }

    @Test
    fun o_provider_so_compartilha_a_pasta_dos_downloads() {
        val paths = xml("res/xml/update_paths.xml")
        val shared = (0 until paths.childNodes.length).map { paths.childNodes.item(it) }.filterIsInstance<Element>()
        assertEquals(1, shared.size)
        assertEquals("cache-path", shared.single().tagName)
        // Same folder as UpdateInstaller.updatesDir (cacheDir/updates).
        assertEquals("updates/", shared.single().getAttribute("path"))
    }

    @Test
    fun nenhum_receiver_nem_sessao_propria_de_instalacao() {
        assertTrue(xml("AndroidManifest.xml").children("receiver").isEmpty())
        val sources = File(main, "kotlin").walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
        assertTrue(sources.isNotEmpty())
        sources.forEach { file ->
            val text = file.readText()
            assertFalse(file.path, text.contains("PackageInstaller"))
            assertFalse(file.path, text.contains("packageInstaller"))
        }
    }
}
