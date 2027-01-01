package com.sudravirodhin.tinyquill.overlay

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class OverlayGeometryTest {
    @Test
    fun defaultRestingYPlacesOverlayInLowerThumbZone() {
        val y = OverlayGeometry.defaultRestingY(
            screenHeightPx = 2400,
            overlayHeightPx = 168,
            topInsetPx = 72,
            bottomInsetPx = 60,
        )
        // ~72% of 2400 = 1728, minus half height (84) = 1644
        assertEquals(1644, y)
    }

    @Test
    fun imeLiftClampsOverlayTwelveDpAboveKeyboardAndReturnsWhenClosed() {
        val savedY = 1700
        val overlayH = 168
        val imeTop = 1400
        val imeGap = 36 // 12dp @ 3x density

        val lifted = OverlayGeometry.computeEffectiveY(
            savedY = savedY,
            overlayHeightPx = overlayH,
            screenHeightPx = 2400,
            topInsetPx = 72,
            bottomInsetPx = 60,
            imeTopPx = imeTop,
            imeGapPx = imeGap,
        )
        assertEquals(imeTop - imeGap - overlayH, lifted)
        assertTrue(lifted + overlayH <= imeTop - imeGap)

        val restored = OverlayGeometry.computeEffectiveY(
            savedY = savedY,
            overlayHeightPx = overlayH,
            screenHeightPx = 2400,
            topInsetPx = 72,
            bottomInsetPx = 60,
            imeTopPx = null,
            imeGapPx = imeGap,
        )
        assertEquals(savedY, restored)
    }

    @Test
    fun savedYAboveKeyboardIsNotPushedDownByIme() {
        val savedY = 600
        val lifted = OverlayGeometry.computeEffectiveY(
            savedY = savedY,
            overlayHeightPx = 168,
            screenHeightPx = 2400,
            topInsetPx = 72,
            bottomInsetPx = 60,
            imeTopPx = 1400,
            imeGapPx = 36,
        )
        assertEquals(savedY, lifted)
    }

    @Test
    fun rotationClampsSavedYWithinLandscapeBounds() {
        val portraitSavedY = 1900
        val landscapeY = OverlayGeometry.computeEffectiveY(
            savedY = portraitSavedY,
            overlayHeightPx = 168,
            screenHeightPx = 1080,
            topInsetPx = 72,
            bottomInsetPx = 60,
            imeTopPx = null,
            imeGapPx = 36,
        )
        assertEquals(1080 - 60 - 168, landscapeY)
    }

    @Test
    fun edgeSnapChoosesNearestScreenEdge() {
        assertEquals(DockSide.LEFT, OverlayGeometry.snapDockSide(200f, 1080))
        assertEquals(DockSide.LEFT, OverlayGeometry.snapDockSide(539f, 1080))
        assertEquals(DockSide.RIGHT, OverlayGeometry.snapDockSide(540f, 1080))
        assertEquals(DockSide.RIGHT, OverlayGeometry.snapDockSide(950f, 1080))
    }

    @Test
    fun dismissZoneDetectsBottomCenterDropOnly() {
        val screenW = 1080
        val screenH = 2400
        val radius = 156f
        val bottomMargin = 192f

        // Directly on dismiss target center (540, 2208)
        assertTrue(
            OverlayGeometry.isInDismissZone(540f, 2208f, screenW, screenH, radius, bottomMargin),
        )
        // Slightly off-center within radius
        assertTrue(
            OverlayGeometry.isInDismissZone(610f, 2150f, screenW, screenH, radius, bottomMargin),
        )
        // Far to the right edge or upper screen
        assertFalse(
            OverlayGeometry.isInDismissZone(980f, 2208f, screenW, screenH, radius, bottomMargin),
        )
        assertFalse(
            OverlayGeometry.isInDismissZone(540f, 1500f, screenW, screenH, radius, bottomMargin),
        )
    }

    @Test
    fun dockSidePrefRoundTripsCleanly() {
        assertEquals(DockSide.LEFT, DockSide.fromPref("left"))
        assertEquals(DockSide.RIGHT, DockSide.fromPref("right"))
        assertEquals(DockSide.RIGHT, DockSide.fromPref(null))
        assertEquals(DockSide.RIGHT, DockSide.fromPref("unknown"))
    }
}
