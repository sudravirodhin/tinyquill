package com.sudravirodhin.tinyquill.speech

enum class SilenceDecision {
    CONTINUE,
    SPEECH_STARTED,
    END_OF_SPEECH,
    INITIAL_SILENCE_TIMEOUT,
}

data class SilenceConfig(
    val speechRmsThreshold: Float = 0.018f,
    val initialSilenceTimeoutMs: Long = 6_000L,
    val postSpeechSilenceMs: Long = 2_000L,
    val minSessionLengthMs: Long = 0L,
) {
    companion object {
        private const val MIN_POST_SPEECH_MS = 800L
        private const val MAX_POST_SPEECH_MS = 15_000L
        private const val MAX_MIN_SESSION_MS = 30_000L

        fun fromIntentExtras(
            completeSilenceMs: Long?,
            possiblyCompleteSilenceMs: Long?,
            minLengthMs: Long?,
        ): SilenceConfig {
            val requestedSilence = when {
                completeSilenceMs != null && completeSilenceMs > 0L -> completeSilenceMs
                possiblyCompleteSilenceMs != null && possiblyCompleteSilenceMs > 0L -> possiblyCompleteSilenceMs
                else -> 2_000L
            }.coerceIn(MIN_POST_SPEECH_MS, MAX_POST_SPEECH_MS)

            val requestedMinLen = (minLengthMs ?: 0L).coerceIn(0L, MAX_MIN_SESSION_MS)
            return SilenceConfig(
                postSpeechSilenceMs = requestedSilence,
                minSessionLengthMs = requestedMinLen,
            )
        }
    }
}

/**
 * Pure, unit-testable end-of-speech detector used by RecognitionService and
 * ACTION_RECOGNIZE_SPEECH. Uses both audio RMS and live preview changes to
 * distinguish active speech from silence.
 */
class SilenceDetector(
    private val config: SilenceConfig,
    private val startTimeMs: Long,
) {
    private var hasSpeechStarted: Boolean = false
    private var lastSpeechAtMs: Long = startTimeMs

    val speechStarted: Boolean
        get() = hasSpeechStarted

    fun onChunk(nowMs: Long, rms: Float, previewChanged: Boolean): SilenceDecision {
        val active = rms >= config.speechRmsThreshold || previewChanged
        if (active) {
            lastSpeechAtMs = nowMs
            return if (!hasSpeechStarted) {
                hasSpeechStarted = true
                SilenceDecision.SPEECH_STARTED
            } else {
                SilenceDecision.CONTINUE
            }
        }

        val elapsed = (nowMs - startTimeMs).coerceAtLeast(0L)
        if (!hasSpeechStarted) {
            return if (elapsed >= maxOf(config.initialSilenceTimeoutMs, config.minSessionLengthMs)) {
                SilenceDecision.INITIAL_SILENCE_TIMEOUT
            } else {
                SilenceDecision.CONTINUE
            }
        }

        val silentFor = (nowMs - lastSpeechAtMs).coerceAtLeast(0L)
        return if (elapsed >= config.minSessionLengthMs && silentFor >= config.postSpeechSilenceMs) {
            SilenceDecision.END_OF_SPEECH
        } else {
            SilenceDecision.CONTINUE
        }
    }

    companion object {
        /**
         * Maps normalized PCM RMS [0f..1f] to the [-2f..10f] range expected by
         * RecognitionService.Callback.rmsChanged().
         */
        fun rmsToAndroidDb(rms: Float): Float {
            val clamped = rms.coerceIn(0f, 1f)
            return -2f + (clamped * 12f)
        }
    }
}
