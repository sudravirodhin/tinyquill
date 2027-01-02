package com.sudravirodhin.tinyquill.audio

import com.sudravirodhin.tinyquill.ui.formatDuration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class EarconAndFormatTest {
    @Test
    fun synthesizedEarconsHaveNonZeroBoundedWaveform() {
        val start = EarconPlayer.synthesizeStartChime()
        val stop = EarconPlayer.synthesizeStopChime()

        assertTrue(start.size > 1000)
        assertTrue(stop.size > 1000)
        assertTrue(start.any { abs(it.toInt()) > 500 })
        assertTrue(stop.any { abs(it.toInt()) > 500 })
        // Fade-in starts at 0 so there's no click/pop
        assertEquals(0, start.first().toInt())
        assertEquals(0, stop.first().toInt())
    }

    @Test
    fun formatDurationHandlesSubSecondAndMultiSecondValues() {
        assertEquals("<1s", formatDuration(0L))
        assertEquals("0.1s", formatDuration(50L))
        assertEquals("1.4s", formatDuration(1_420L))
        assertEquals("12s", formatDuration(12_300L))
    }
}
