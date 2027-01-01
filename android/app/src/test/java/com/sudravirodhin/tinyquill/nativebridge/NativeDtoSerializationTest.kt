package com.sudravirodhin.tinyquill.nativebridge

import com.sudravirodhin.tinyquill.audio.MicRecorder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class NativeDtoSerializationTest {
    @Test
    fun decodesPhase2SessionFinishJson() {
        val json = """
            {
              "text": "Hello TinyQuill.",
              "autoFixes": [{"heard": "tiny quill", "replacedWith": "TinyQuill"}],
              "suggestions": [{"heard": "kube", "suggested": "kubectl"}],
              "durationMs": 1450
            }
        """.trimIndent()
        val dto = TinyQuillJson.instance.decodeFromString(SessionFinishDto.serializer(), json)
        assertEquals("Hello TinyQuill.", dto.text)
        assertEquals(1, dto.autoFixes.size)
        assertEquals("TinyQuill", dto.autoFixes[0].replacedWith)
        assertEquals(1, dto.suggestions.size)
        assertEquals(1450L, dto.durationMs)
    }

    @Test
    fun decodesPhase2DictionaryStatsAndHistoryJson() {
        val statsJson = """
            {"canonicalCount":12,"hotwordCount":12,"maxHotwords":64,"explicitRuleCount":3,"ignoredCount":1}
        """.trimIndent()
        val stats = TinyQuillJson.instance.decodeFromString(DictionaryStatsDto.serializer(), statsJson)
        assertEquals(64, stats.maxHotwords)
        assertEquals(3, stats.explicitRuleCount)

        val historyJson = """
            [{"timestamp":"2026-12-31T20:00:00Z","text":"Testing","durationMs":900}]
        """.trimIndent()
        val history: List<HistoryEntryDto> = TinyQuillJson.instance.decodeFromString(historyJson)
        assertEquals(1, history.size)
        assertEquals("Testing", history[0].text)
    }

    @Test
    fun micRecorderComputesBoundedRms() {
        assertEquals(0f, MicRecorder.computeRms(ShortArray(160), 160), 0.0001f)
        val loud = ShortArray(160) { 16384 }
        val rms = MicRecorder.computeRms(loud, 160)
        assertTrue(rms in 0.49f..0.51f)
    }
}
