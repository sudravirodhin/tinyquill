package com.sudravirodhin.tinyquill.audio

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Process
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.sqrt

/**
 * Strictly OpenOnPress 16 kHz mono PCM16 microphone capture backed by Android AudioRecord.
 * Never opens the microphone until [start] is called and releases immediately on [stop].
 */
class MicRecorder {
    private val running = AtomicBoolean(false)
    @Volatile
    private var audioRecord: AudioRecord? = null
    @Volatile
    private var readerThread: Thread? = null

    val isRecording: Boolean
        get() = running.get()

    @SuppressLint("MissingPermission")
    fun start(
        onPcmChunk: (pcm: ShortArray, len: Int, rms: Float) -> Unit,
        onError: (Throwable) -> Unit,
    ) {
        if (!running.compareAndSet(false, true)) return

        val minBufBytes = AudioRecord.getMinBufferSize(
            SAMPLE_RATE_HZ,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        ).coerceAtLeast(CHUNK_SAMPLES * 2 * 4)

        val record = createAudioRecord(minBufBytes)
        if (record == null) {
            running.set(false)
            onError(IllegalStateException("Could not initialize AudioRecord (VOICE_RECOGNITION or MIC)"))
            return
        }

        audioRecord = record
        try {
            record.startRecording()
        } catch (e: Exception) {
            running.set(false)
            runCatching { record.release() }
            audioRecord = null
            onError(e)
            return
        }

        val thread = Thread(
            {
                Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
                val buffer = ShortArray(CHUNK_SAMPLES)
                try {
                    while (running.get()) {
                        val read = record.read(buffer, 0, buffer.size)
                        if (read > 0) {
                            val rms = computeRms(buffer, read)
                            onPcmChunk(buffer, read, rms)
                        } else if (read < 0) {
                            if (running.get()) {
                                onError(IllegalStateException("AudioRecord.read returned $read"))
                            }
                            break
                        }
                    }
                } catch (e: Throwable) {
                    if (running.get()) {
                        onError(e)
                    }
                } finally {
                    runCatching { record.stop() }
                    runCatching { record.release() }
                    if (audioRecord === record) {
                        audioRecord = null
                    }
                    running.set(false)
                }
            },
            "tinyquill-mic",
        )
        readerThread = thread
        thread.start()
    }

    fun stop() {
        running.set(false)
        val record = audioRecord
        if (record != null) {
            runCatching { record.stop() }
        }
        val thread = readerThread
        if (thread != null && thread !== Thread.currentThread()) {
            runCatching { thread.join(400) }
        }
        readerThread = null
    }

    @SuppressLint("MissingPermission")
    private fun createAudioRecord(bufferBytes: Int): AudioRecord? {
        val sources = intArrayOf(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            MediaRecorder.AudioSource.MIC,
        )
        for (source in sources) {
            val candidate = runCatching {
                AudioRecord(
                    source,
                    SAMPLE_RATE_HZ,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufferBytes,
                )
            }.getOrNull()

            if (candidate != null && candidate.state == AudioRecord.STATE_INITIALIZED) {
                return candidate
            }
            candidate?.release()
        }
        return null
    }

    companion object {
        const val SAMPLE_RATE_HZ = 16_000
        const val CHUNK_SAMPLES = 1_600 // 100 ms at 16 kHz

        fun computeRms(pcm: ShortArray, len: Int): Float {
            val count = len.coerceAtMost(pcm.size)
            if (count <= 0) return 0f
            var sumSq = 0.0
            for (i in 0 until count) {
                val norm = pcm[i] / 32768.0
                sumSq += norm * norm
            }
            return sqrt(sumSq / count).toFloat().coerceIn(0f, 1f)
        }
    }
}
