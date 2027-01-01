package com.sudravirodhin.tinyquill.audio

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import kotlin.math.PI
import kotlin.math.min
import kotlin.math.sin

/**
 * Lightweight 100% offline synthesized audio earcons for dictation start/stop.
 * Disabled by default; enabled via Settings -> Audio earcons.
 */
class EarconPlayer {
    private val startPcm: ShortArray by lazy { synthesizeStartChime() }
    private val stopPcm: ShortArray by lazy { synthesizeStopChime() }

    fun playStart() {
        playAsync(startPcm)
    }

    fun playStop() {
        playAsync(stopPcm)
    }

    private fun playAsync(pcm: ShortArray) {
        Thread(
            {
                runCatching {
                    val bufferBytes = pcm.size * 2
                    val track = AudioTrack.Builder()
                        .setAudioAttributes(
                            AudioAttributes.Builder()
                                .setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
                                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                                .build(),
                        )
                        .setAudioFormat(
                            AudioFormat.Builder()
                                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                                .setSampleRate(SAMPLE_RATE)
                                .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                                .build(),
                        )
                        .setBufferSizeInBytes(bufferBytes)
                        .setTransferMode(AudioTrack.MODE_STATIC)
                        .build()

                    track.write(pcm, 0, pcm.size)
                    track.play()
                    val durationMs = (pcm.size * 1000L / SAMPLE_RATE) + 40L
                    Thread.sleep(durationMs)
                    track.stop()
                    track.release()
                }
            },
            "tinyquill-earcon",
        ).apply { isDaemon = true }.start()
    }

    companion object {
        const val SAMPLE_RATE = 44_100

        internal fun synthesizeStartChime(): ShortArray =
            synthesizeTwoTone(freq1Hz = 587.33, freq2Hz = 880.0, toneMs = 42, amplitude = 0.16)

        internal fun synthesizeStopChime(): ShortArray =
            synthesizeTwoTone(freq1Hz = 783.99, freq2Hz = 523.25, toneMs = 45, amplitude = 0.15)

        internal fun synthesizeTwoTone(
            freq1Hz: Double,
            freq2Hz: Double,
            toneMs: Int,
            amplitude: Double,
        ): ShortArray {
            val samplesPerTone = (SAMPLE_RATE * toneMs) / 1000
            val total = samplesPerTone * 2
            val out = ShortArray(total)
            val fadeSamples = min(samplesPerTone / 4, 220)

            for (i in 0 until total) {
                val local = if (i < samplesPerTone) i else i - samplesPerTone
                val freq = if (i < samplesPerTone) freq1Hz else freq2Hz
                val env = when {
                    local < fadeSamples -> local.toDouble() / fadeSamples
                    local > samplesPerTone - fadeSamples -> (samplesPerTone - local).toDouble() / fadeSamples
                    else -> 1.0
                }.coerceIn(0.0, 1.0)
                val sample = sin(2.0 * PI * freq * local / SAMPLE_RATE) * amplitude * env
                out[i] = (sample * Short.MAX_VALUE).toInt().coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt()).toShort()
            }
            return out
        }
    }
}
