package com.sudravirodhin.tinyquill.models

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.zip.GZIPInputStream

data class PinnedModelSpec(
    val gzFileName: String,
    val destFileName: String,
    val expectedGzBytes: Long,
    val expectedGzSha256: String,
)

sealed interface ModelDownloadState {
    data object NotDownloaded : ModelDownloadState
    data class Downloading(
        val fileName: String,
        val progress: Float,
        val bytesDownloaded: Long,
        val totalBytes: Long,
    ) : ModelDownloadState

    data object Ready : ModelDownloadState
    data class Error(val message: String) : ModelDownloadState
}

class ModelManager(private val modelsDir: File) {
    private val _state = MutableStateFlow(computeInitialState())
    val state: StateFlow<ModelDownloadState> = _state.asStateFlow()

    val asrModelFile: File
        get() = File(modelsDir, ASR_MODEL.destFileName)

    val vadModelFile: File
        get() = File(modelsDir, VAD_MODEL.destFileName)

    fun areModelsReady(): Boolean =
        asrModelFile.isFile && asrModelFile.length() > 0L &&
            vadModelFile.isFile && vadModelFile.length() > 0L

    private fun computeInitialState(): ModelDownloadState =
        if (areModelsReady()) ModelDownloadState.Ready else ModelDownloadState.NotDownloaded

    fun refreshState() {
        if (_state.value !is ModelDownloadState.Downloading) {
            _state.value = computeInitialState()
        }
    }

    suspend fun downloadModels(): Result<Unit> = withContext(Dispatchers.IO) {
        if (areModelsReady()) {
            _state.value = ModelDownloadState.Ready
            return@withContext Result.success(Unit)
        }

        if (!modelsDir.exists() && !modelsDir.mkdirs()) {
            val err = "Could not create models directory: ${modelsDir.absolutePath}"
            _state.value = ModelDownloadState.Error(err)
            return@withContext Result.failure(IOException(err))
        }

        val totalExpectedBytes = ALL_MODELS.sumOf { it.expectedGzBytes }
        var completedBytes = 0L

        try {
            for (spec in ALL_MODELS) {
                val destFile = File(modelsDir, spec.destFileName)
                if (destFile.isFile && destFile.length() > 0L) {
                    completedBytes += spec.expectedGzBytes
                    continue
                }

                val gzTemp = File(modelsDir, "${spec.gzFileName}.tmp")
                try {
                    downloadWithFallback(spec, gzTemp) { fileDownloaded ->
                        val overall = (completedBytes + fileDownloaded).coerceAtMost(totalExpectedBytes)
                        val progress = if (totalExpectedBytes > 0L) {
                            overall.toFloat() / totalExpectedBytes.toFloat()
                        } else {
                            0f
                        }
                        _state.value = ModelDownloadState.Downloading(
                            fileName = spec.gzFileName,
                            progress = progress,
                            bytesDownloaded = overall,
                            totalBytes = totalExpectedBytes,
                        )
                    }

                    verifySha256AndGunzip(
                        gzFile = gzTemp,
                        expectedSha256 = spec.expectedGzSha256,
                        destFile = destFile,
                    )
                    completedBytes += spec.expectedGzBytes
                } finally {
                    if (gzTemp.exists()) {
                        gzTemp.delete()
                    }
                }
            }

            _state.value = ModelDownloadState.Ready
            Result.success(Unit)
        } catch (e: Exception) {
            val message = e.message ?: e.javaClass.simpleName
            _state.value = ModelDownloadState.Error(message)
            Result.failure(e)
        }
    }

    fun clearCache() {
        modelsDir.listFiles()?.forEach { it.delete() }
        _state.value = ModelDownloadState.NotDownloaded
    }

    private fun downloadWithFallback(
        spec: PinnedModelSpec,
        destGz: File,
        onProgress: (Long) -> Unit,
    ) {
        val urls = listOf(
            PRIMARY_URL_BASE + spec.gzFileName,
            FALLBACK_URL_BASE + spec.gzFileName,
        )
        var lastError: Exception? = null
        for (urlStr in urls) {
            try {
                downloadUrlToFile(urlStr, destGz, onProgress)
                return
            } catch (e: Exception) {
                lastError = e
                destGz.delete()
            }
        }
        throw IOException(
            "Failed to download ${spec.gzFileName}: ${lastError?.message ?: "unknown error"}",
            lastError,
        )
    }

    private fun downloadUrlToFile(
        urlStr: String,
        destFile: File,
        onProgress: (Long) -> Unit,
    ) {
        val connection = (URL(urlStr).openConnection() as HttpURLConnection).apply {
            instanceFollowRedirects = true
            connectTimeout = 20_000
            readTimeout = 60_000
            requestMethod = "GET"
            setRequestProperty("User-Agent", "TinyQuill-Android/0.1")
        }
        try {
            val code = connection.responseCode
            if (code !in 200..299) {
                throw IOException("HTTP $code for $urlStr")
            }
            connection.inputStream.use { input ->
                FileOutputStream(destFile).use { output ->
                    val buffer = ByteArray(64 * 1024)
                    var total = 0L
                    var lastEmit = 0L
                    while (true) {
                        val read = input.read(buffer)
                        if (read == -1) break
                        output.write(buffer, 0, read)
                        total += read
                        if (total - lastEmit >= 128 * 1024) {
                            onProgress(total)
                            lastEmit = total
                        }
                    }
                    output.flush()
                    onProgress(total)
                }
            }
        } finally {
            connection.disconnect()
        }
    }

    companion object {
        const val UPSTREAM_COMMIT = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84"
        const val PRIMARY_URL_BASE =
            "https://raw.githubusercontent.com/dkaraush/tinyasr/$UPSTREAM_COMMIT/models/"
        const val FALLBACK_URL_BASE =
            "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/"

        val ASR_MODEL = PinnedModelSpec(
            gzFileName = "en-ru-uk.tzf.gz",
            destFileName = "en-ru-uk.tzf",
            expectedGzBytes = 33_400_935L,
            expectedGzSha256 = "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
        )

        val VAD_MODEL = PinnedModelSpec(
            gzFileName = "silero_vad.onnx.gz",
            destFileName = "silero_vad.onnx",
            expectedGzBytes = 1_936_861L,
            expectedGzSha256 = "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
        )

        val ALL_MODELS: List<PinnedModelSpec> = listOf(VAD_MODEL, ASR_MODEL)

        fun sha256Hex(file: File): String {
            val digest = MessageDigest.getInstance("SHA-256")
            FileInputStream(file).use { input ->
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    val read = input.read(buffer)
                    if (read == -1) break
                    digest.update(buffer, 0, read)
                }
            }
            return digest.digest().joinToString("") { "%02x".format(it) }
        }

        /**
         * Verifies exact SHA-256 on the raw `.gz` file, then gunzips to a `.tmp` sibling
         * and atomically renames into [destFile].
         */
        fun verifySha256AndGunzip(
            gzFile: File,
            expectedSha256: String,
            destFile: File,
        ) {
            val actualSha = sha256Hex(gzFile)
            if (!actualSha.equals(expectedSha256, ignoreCase = true)) {
                throw SecurityException(
                    "SHA-256 mismatch for ${gzFile.name}: expected $expectedSha256, got $actualSha",
                )
            }

            val tmpOut = File(destFile.parentFile, "${destFile.name}.tmp")
            try {
                GZIPInputStream(FileInputStream(gzFile)).use { gzipIn ->
                    FileOutputStream(tmpOut).use { out ->
                        val buffer = ByteArray(64 * 1024)
                        while (true) {
                            val read = gzipIn.read(buffer)
                            if (read == -1) break
                            out.write(buffer, 0, read)
                        }
                        out.flush()
                    }
                }
                if (destFile.exists() && !destFile.delete()) {
                    throw IOException("Could not replace existing model file: ${destFile.name}")
                }
                if (!tmpOut.renameTo(destFile)) {
                    throw IOException("Atomic rename failed for ${destFile.name}")
                }
            } catch (e: Exception) {
                tmpOut.delete()
                throw e
            }
        }
    }
}
