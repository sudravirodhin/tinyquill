package com.sudravirodhin.tinyquill.overlay

import kotlin.math.hypot

enum class DockSide(val prefValue: String) {
    LEFT("left"),
    RIGHT("right"),
    ;

    companion object {
        fun fromPref(value: String?): DockSide =
            if (value.equals("left", ignoreCase = true)) LEFT else RIGHT
    }
}

/**
 * Pure, unit-testable geometry helpers for the floating dictation overlay:
 * - Default lower-right thumb-zone resting position
 * - Live IME auto-lift clamping (12dp above keyboard top)
 * - Rotation-safe Y clamping
 * - Left/right edge snapping on drag release
 * - Bottom-center circular X dismiss target hit-testing
 */
object OverlayGeometry {
    const val DEFAULT_Y_FRACTION = 0.72f

    fun defaultRestingY(
        screenHeightPx: Int,
        overlayHeightPx: Int,
        topInsetPx: Int,
        bottomInsetPx: Int,
    ): Int {
        val raw = (screenHeightPx * DEFAULT_Y_FRACTION).toInt() - (overlayHeightPx / 2)
        return clampRestingY(raw, overlayHeightPx, screenHeightPx, topInsetPx, bottomInsetPx)
    }

    fun clampRestingY(
        yPx: Int,
        overlayHeightPx: Int,
        screenHeightPx: Int,
        topInsetPx: Int,
        bottomInsetPx: Int,
    ): Int {
        val maxY = (screenHeightPx - bottomInsetPx - overlayHeightPx).coerceAtLeast(topInsetPx)
        return yPx.coerceIn(topInsetPx, maxY)
    }

    fun computeEffectiveY(
        savedY: Int,
        overlayHeightPx: Int,
        screenHeightPx: Int,
        topInsetPx: Int,
        bottomInsetPx: Int,
        imeTopPx: Int?,
        imeGapPx: Int,
    ): Int {
        val resting = if (savedY < 0) {
            defaultRestingY(screenHeightPx, overlayHeightPx, topInsetPx, bottomInsetPx)
        } else {
            clampRestingY(savedY, overlayHeightPx, screenHeightPx, topInsetPx, bottomInsetPx)
        }

        if (imeTopPx == null || imeTopPx <= 0) {
            return resting
        }

        val maxAboveIme = (imeTopPx - imeGapPx - overlayHeightPx).coerceAtLeast(topInsetPx)
        return resting.coerceAtMost(maxAboveIme)
    }

    fun snapDockSide(centerXPx: Float, screenWidthPx: Int): DockSide =
        if (centerXPx < screenWidthPx / 2f) DockSide.LEFT else DockSide.RIGHT

    fun dismissZoneCenter(
        screenWidthPx: Int,
        screenHeightPx: Int,
        bottomMarginPx: Float,
    ): Pair<Float, Float> {
        val cx = screenWidthPx / 2f
        val cy = (screenHeightPx - bottomMarginPx).coerceAtLeast(0f)
        return cx to cy
    }

    fun isInDismissZone(
        fingerRawXPx: Float,
        fingerRawYPx: Float,
        screenWidthPx: Int,
        screenHeightPx: Int,
        dismissRadiusPx: Float,
        bottomMarginPx: Float,
    ): Boolean {
        val (cx, cy) = dismissZoneCenter(screenWidthPx, screenHeightPx, bottomMarginPx)
        return hypot((fingerRawXPx - cx).toDouble(), (fingerRawYPx - cy).toDouble()) <= dismissRadiusPx
    }
}
