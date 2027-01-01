package com.sudravirodhin.tinyquill.models

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.FileOutputStream
import java.util.zip.GZIPOutputStream

class ModelManagerTest {
    @get:Rule
    val tempFolder = TemporaryFolder()

    @Test
    fun verifySha256AndGunzipExtractsAtomicallyOnMatch() {
        val dir = tempFolder.newFolder("models")
        val gzFile = File(dir, "sample.bin.gz")
        val destFile = File(dir, "sample.bin")
        val payload = "TinyQuill offline model payload!".toByteArray(Charsets.UTF_8)

        GZIPOutputStream(FileOutputStream(gzFile)).use { it.write(payload) }
        val expectedSha = ModelManager.sha256Hex(gzFile)

        ModelManager.verifySha256AndGunzip(gzFile, expectedSha, destFile)

        assertTrue(destFile.isFile)
        assertEquals("TinyQuill offline model payload!", destFile.readText(Charsets.UTF_8))
        assertFalse(File(dir, "sample.bin.tmp").exists())
    }

    @Test
    fun verifySha256AndGunzipRejectsMismatchWithoutCreatingDest() {
        val dir = tempFolder.newFolder("models_bad")
        val gzFile = File(dir, "sample.bin.gz")
        val destFile = File(dir, "sample.bin")

        GZIPOutputStream(FileOutputStream(gzFile)).use {
            it.write("tampered".toByteArray(Charsets.UTF_8))
        }

        try {
            ModelManager.verifySha256AndGunzip(
                gzFile = gzFile,
                expectedSha256 = "0".repeat(64),
                destFile = destFile,
            )
            fail("Expected SecurityException on SHA-256 mismatch")
        } catch (_: SecurityException) {
            // Expected
        }

        assertFalse(destFile.exists())
        assertFalse(File(dir, "sample.bin.tmp").exists())
    }

    @Test
    fun modelManagerTracksReadyAndClearCache() {
        val dir = tempFolder.newFolder("mgr")
        val manager = ModelManager(dir)
        assertFalse(manager.areModelsReady())
        assertEquals(ModelDownloadState.NotDownloaded, manager.state.value)

        manager.asrModelFile.writeBytes(byteArrayOf(1, 2, 3))
        manager.vadModelFile.writeBytes(byteArrayOf(4, 5, 6))
        manager.refreshState()

        assertTrue(manager.areModelsReady())
        assertEquals(ModelDownloadState.Ready, manager.state.value)

        manager.clearCache()
        assertFalse(manager.areModelsReady())
        assertEquals(ModelDownloadState.NotDownloaded, manager.state.value)
    }
}
