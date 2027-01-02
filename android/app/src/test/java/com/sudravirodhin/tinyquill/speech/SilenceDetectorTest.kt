package com.sudravirodhin.tinyquill.speech

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SilenceDetectorTest {
    @Test
    fun emitsInitialTimeoutWhenNoSpeechOccurs() {
        val detector = SilenceDetector(
            config = SilenceConfig(initialSilenceTimeoutMs = 6_000L, postSpeechSilenceMs = 2_000L),
            startTimeMs = 1_000L,
        )
        assertEquals(SilenceDecision.CONTINUE, detector.onChunk(nowMs = 3_000L, rms = 0.002f, previewChanged = false))
        assertEquals(SilenceDecision.CONTINUE, detector.onChunk(nowMs = 6_999L, rms = 0.002f, previewChanged = false))
        assertEquals(
            SilenceDecision.INITIAL_SILENCE_TIMEOUT,
            detector.onChunk(nowMs = 7_000L, rms = 0.002f, previewChanged = false),
        )
        assertFalse(detector.speechStarted)
    }

    @Test
    fun emitsSpeechStartedThenEndOfSpeechAfterPostSpeechSilence() {
        val detector = SilenceDetector(
            config = SilenceConfig(
                speechRmsThreshold = 0.018f,
                initialSilenceTimeoutMs = 6_000L,
                postSpeechSilenceMs = 2_000L,
            ),
            startTimeMs = 0L,
        )
        assertEquals(SilenceDecision.SPEECH_STARTED, detector.onChunk(nowMs = 500L, rms = 0.05f, previewChanged = false))
        assertTrue(detector.speechStarted)
        assertEquals(SilenceDecision.CONTINUE, detector.onChunk(nowMs = 1_500L, rms = 0.005f, previewChanged = false))
        // Preview change refreshes silence timer even if RMS dips.
        assertEquals(SilenceDecision.CONTINUE, detector.onChunk(nowMs = 2_400L, rms = 0.001f, previewChanged = true))
        assertEquals(SilenceDecision.CONTINUE, detector.onChunk(nowMs = 4_399L, rms = 0.001f, previewChanged = false))
        assertEquals(SilenceDecision.END_OF_SPEECH, detector.onChunk(nowMs = 4_400L, rms = 0.001f, previewChanged = false))
    }

    @Test
    fun respectsMinSessionLengthBeforeEndingSpeech() {
        val detector = SilenceDetector(
            config = SilenceConfig(postSpeechSilenceMs = 1_000L, minSessionLengthMs = 5_000L),
            startTimeMs = 0L,
        )
        assertEquals(SilenceDecision.SPEECH_STARTED, detector.onChunk(nowMs = 300L, rms = 0.08f, previewChanged = false))
        assertEquals(SilenceDecision.CONTINUE, detector.onChunk(nowMs = 2_000L, rms = 0.001f, previewChanged = false))
        assertEquals(SilenceDecision.END_OF_SPEECH, detector.onChunk(nowMs = 5_000L, rms = 0.001f, previewChanged = false))
    }

    @Test
    fun clampsIntentExtrasAndUsesDefaults() {
        val defaults = SilenceConfig.fromIntentExtras(null, null, null)
        assertEquals(2_000L, defaults.postSpeechSilenceMs)
        assertEquals(0L, defaults.minSessionLengthMs)

        val clampedLow = SilenceConfig.fromIntentExtras(100L, null, -50L)
        assertEquals(800L, clampedLow.postSpeechSilenceMs)
        assertEquals(0L, clampedLow.minSessionLengthMs)

        val fromPossibly = SilenceConfig.fromIntentExtras(0L, 3_500L, 1_200L)
        assertEquals(3_500L, fromPossibly.postSpeechSilenceMs)
        assertEquals(1_200L, fromPossibly.minSessionLengthMs)

        val clampedHigh = SilenceConfig.fromIntentExtras(60_000L, null, 90_000L)
        assertEquals(15_000L, clampedHigh.postSpeechSilenceMs)
        assertEquals(30_000L, clampedHigh.minSessionLengthMs)
    }

    @Test
    fun mapsRmsIntoAndroidDbRange() {
        assertEquals(-2f, SilenceDetector.rmsToAndroidDb(0f), 0.001f)
        assertEquals(-2f, SilenceDetector.rmsToAndroidDb(-1f), 0.001f)
        assertEquals(4f, SilenceDetector.rmsToAndroidDb(0.5f), 0.001f)
        assertEquals(10f, SilenceDetector.rmsToAndroidDb(1f), 0.001f)
        assertEquals(10f, SilenceDetector.rmsToAndroidDb(2f), 0.001f)
    }
}
