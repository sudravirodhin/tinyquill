package com.sudravirodhin.tinyquill.overlay

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.provider.Settings
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import com.sudravirodhin.tinyquill.R
import kotlin.math.abs

/**
 * Floating dictation overlay rendered via TYPE_APPLICATION_OVERLAY + FLAG_NOT_FOCUSABLE
 * so it never steals focus from the active text field.
 *
 * Design:
 * - Idle: 56x56dp rounded square (16dp radius) at ~85% opacity, dark surface (#EE141418),
 *   centered mic vector icon (no text label), subtle mint border (#7CE7B6).
 * - EdgeTab: 28x56dp rounded side handle docked flush to left/right screen edge.
 * - Listening: ~56dp-tall dark horizontal pill expanding AWAY from docked edge so the
 *   44x44dp Stop button remains directly under the user's thumb (right-docked:
 *   [Cancel X] [pulsing RMS dot + preview] [Stop]; left-docked mirrors Stop/Cancel).
 *   Tapping EITHER Stop OR the preview area finishes recording; only Cancel X cancels.
 * - Live IME auto-lift: clamps bottom 12dp above IME top when keyboard is visible,
 *   returning smoothly to saved resting Y when keyboard closes.
 * - Dragging Idle/EdgeTab shows a bottom-center circular X dismiss zone that hides the
 *   overlay for the current text field only; releasing elsewhere snaps cleanly to left/right
 *   edge and persists (dockSide, savedY).
 */
class FloatingPillOverlay(
    private val context: Context,
    initialDockSide: DockSide,
    initialSavedY: Int,
    private val onTapStartOrStop: () -> Unit,
    private val onHoldStart: () -> Unit,
    private val onHoldStop: () -> Unit,
    private val onCancel: () -> Unit,
    private val onUndoAutoFix: () -> Unit,
    private val onIgnoreAutoFix: () -> Unit,
    private val onDismissForCurrentField: () -> Unit,
    private val onPositionChanged: (DockSide, Int) -> Unit,
    private val isHoldToTalkEnabled: () -> Boolean,
) {
    private val windowManager = context.getSystemService(WindowManager::class.java)
    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop

    private var rootView: LinearLayout? = null
    private var layoutParams: WindowManager.LayoutParams? = null
    private var isAttached = false

    private var dismissTargetView: FrameLayout? = null
    private var dismissTargetAttached = false
    private var dismissTargetCircle: TextView? = null

    private var currentState: PillState = PillState.Hidden
    private var dockSide: DockSide = initialDockSide
    private var savedY: Int = initialSavedY
    private var currentImeTopPx: Int? = null

    // Idle square views
    private lateinit var idleMicIcon: ImageView

    // Edge tab indicator
    private lateinit var edgeHandleBar: View

    // Listening / status / autofix views
    private lateinit var cancelBtn: TextView
    private lateinit var stopBtn: TextView
    private lateinit var contentCluster: LinearLayout
    private lateinit var rmsDot: View
    private lateinit var previewLabel: TextView
    private lateinit var chipPrimaryBtn: TextView
    private lateinit var chipSecondaryBtn: TextView

    fun render(state: PillState) {
        currentState = state
        if (state is PillState.Hidden) {
            hideDismissTarget()
            detach()
            return
        }
        if (!Settings.canDrawOverlays(context)) {
            hideDismissTarget()
            detach()
            return
        }
        ensureAttached()
        bindState(state)
        applyWindowLayout(animatedY = true)
    }

    fun updateImeBounds(imeTopPx: Int?) {
        if (currentImeTopPx == imeTopPx) return
        currentImeTopPx = imeTopPx
        if (isAttached) {
            applyWindowLayout(animatedY = false)
        }
    }

    fun updateSavedPosition(newDockSide: DockSide, newSavedY: Int) {
        dockSide = newDockSide
        savedY = newSavedY
        if (isAttached) {
            bindState(currentState)
            applyWindowLayout(animatedY = false)
        }
    }

    fun onConfigurationChanged() {
        if (isAttached) {
            applyWindowLayout(animatedY = false)
        }
        if (dismissTargetAttached) {
            hideDismissTarget()
        }
    }

    fun detach() {
        hideDismissTarget()
        val view = rootView
        if (isAttached && view != null) {
            runCatching { windowManager.removeView(view) }
        }
        isAttached = false
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun ensureAttached() {
        if (isAttached && rootView != null) return

        val container = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            elevation = dp(8).toFloat()
        }

        idleMicIcon = ImageView(context).apply {
            setImageResource(R.drawable.ic_mic_overlay)
            scaleType = ImageView.ScaleType.CENTER_INSIDE
            contentDescription = "Dictate"
            layoutParams = LinearLayout.LayoutParams(dp(26), dp(26))
        }

        edgeHandleBar = View(context).apply {
            layoutParams = LinearLayout.LayoutParams(dp(4), dp(24))
            background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = dp(2).toFloat()
                setColor(COLOR_MINT)
            }
        }

        cancelBtn = TextView(context).apply {
            text = "✕"
            gravity = Gravity.CENTER
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
            background = squareButtonBackground(COLOR_CHIP_BG, borderColor = COLOR_BORDER)
            layoutParams = LinearLayout.LayoutParams(dp(44), dp(44))
            setOnClickListener { onCancel() }
        }

        stopBtn = TextView(context).apply {
            text = "■"
            gravity = Gravity.CENTER
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
            background = squareButtonBackground(COLOR_STOP_BG, borderColor = COLOR_CORAL)
            layoutParams = LinearLayout.LayoutParams(dp(44), dp(44))
            setOnClickListener { onTapStartOrStop() }
        }

        rmsDot = View(context).apply {
            layoutParams = LinearLayout.LayoutParams(dp(10), dp(10)).apply {
                marginEnd = dp(8)
            }
            background = circleDrawable(COLOR_CORAL)
        }

        previewLabel = TextView(context).apply {
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.START
            maxWidth = dp(185)
        }

        contentCluster = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(10), dp(6), dp(10), dp(6))
            addView(rmsDot)
            addView(previewLabel)
            setOnClickListener {
                if (currentState is PillState.Listening) {
                    onTapStartOrStop()
                }
            }
        }

        chipPrimaryBtn = TextView(context).apply {
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
            gravity = Gravity.CENTER
            setPadding(dp(10), dp(6), dp(10), dp(6))
            background = chipButtonBackground(COLOR_CHIP_BG)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                dp(36),
            ).apply {
                marginStart = dp(6)
            }
        }

        chipSecondaryBtn = TextView(context).apply {
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            gravity = Gravity.CENTER
            setPadding(dp(10), dp(6), dp(10), dp(6))
            background = chipButtonBackground(COLOR_CHIP_BG)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                dp(36),
            ).apply {
                marginStart = dp(6)
            }
        }

        attachDragAndTapListener(container)

        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = gravityForDockSide(dockSide)
            x = edgeMarginForState(currentState)
            y = computeEffectiveY(dp(56))
        }

        rootView = container
        layoutParams = params
        runCatching {
            windowManager.addView(container, params)
            isAttached = true
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun attachDragAndTapListener(view: View) {
        var downRawX = 0f
        var downRawY = 0f
        var startX = 0
        var startY = 0
        var dragged = false
        var holdActive = false
        var inDismiss = false

        view.setOnTouchListener { _, event ->
            val params = layoutParams ?: return@setOnTouchListener false
            val isDraggableState = currentState is PillState.Idle || currentState is PillState.EdgeTab
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downRawX = event.rawX
                    downRawY = event.rawY
                    startX = params.x
                    startY = params.y
                    dragged = false
                    holdActive = false
                    inDismiss = false
                    if (isHoldToTalkEnabled() && isDraggableState) {
                        holdActive = true
                        onHoldStart()
                    }
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - downRawX
                    val dy = event.rawY - downRawY
                    if (!dragged && isDraggableState && !holdActive &&
                        (abs(dx) > touchSlop || abs(dy) > touchSlop)
                    ) {
                        dragged = true
                        showDismissTarget()
                    }
                    if (dragged) {
                        val metrics = context.resources.displayMetrics
                        val screenW = metrics.widthPixels
                        val screenH = metrics.heightPixels
                        val newX = if (dockSide == DockSide.RIGHT) {
                            (startX - dx.toInt()).coerceIn(0, (screenW - view.width).coerceAtLeast(0))
                        } else {
                            (startX + dx.toInt()).coerceIn(0, (screenW - view.width).coerceAtLeast(0))
                        }
                        val newY = OverlayGeometry.clampRestingY(
                            yPx = startY + dy.toInt(),
                            overlayHeightPx = view.height.coerceAtLeast(dp(56)),
                            screenHeightPx = screenH,
                            topInsetPx = dp(24),
                            bottomInsetPx = dp(16),
                        )
                        params.x = newX
                        params.y = newY
                        runCatching { windowManager.updateViewLayout(view, params) }

                        val nowInDismiss = OverlayGeometry.isInDismissZone(
                            fingerRawXPx = event.rawX,
                            fingerRawYPx = event.rawY,
                            screenWidthPx = screenW,
                            screenHeightPx = screenH,
                            dismissRadiusPx = dp(52).toFloat(),
                            bottomMarginPx = dp(64).toFloat(),
                        )
                        if (nowInDismiss != inDismiss) {
                            inDismiss = nowInDismiss
                            highlightDismissTarget(inDismiss)
                        }
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    if (holdActive) {
                        holdActive = false
                        onHoldStop()
                    } else if (dragged) {
                        hideDismissTarget()
                        val metrics = context.resources.displayMetrics
                        val droppedInDismiss = event.actionMasked == MotionEvent.ACTION_UP &&
                            OverlayGeometry.isInDismissZone(
                                fingerRawXPx = event.rawX,
                                fingerRawYPx = event.rawY,
                                screenWidthPx = metrics.widthPixels,
                                screenHeightPx = metrics.heightPixels,
                                dismissRadiusPx = dp(52).toFloat(),
                                bottomMarginPx = dp(64).toFloat(),
                            )
                        if (droppedInDismiss) {
                            onDismissForCurrentField()
                        } else {
                            val newSide = OverlayGeometry.snapDockSide(
                                centerXPx = event.rawX,
                                screenWidthPx = metrics.widthPixels,
                            )
                            val clampedY = OverlayGeometry.clampRestingY(
                                yPx = params.y,
                                overlayHeightPx = view.height.coerceAtLeast(dp(56)),
                                screenHeightPx = metrics.heightPixels,
                                topInsetPx = dp(24),
                                bottomInsetPx = dp(16),
                            )
                            dockSide = newSide
                            savedY = clampedY
                            onPositionChanged(newSide, clampedY)
                            bindState(currentState)
                            applyWindowLayout(animatedY = false)
                        }
                    } else if (event.actionMasked == MotionEvent.ACTION_UP) {
                        when (currentState) {
                            is PillState.Idle, is PillState.EdgeTab, is PillState.Listening -> {
                                onTapStartOrStop()
                            }
                            else -> Unit
                        }
                    }
                    true
                }
                else -> false
            }
        }
    }

    private fun bindState(state: PillState) {
        val container = rootView ?: return
        container.removeAllViews()

        when (state) {
            is PillState.Hidden -> Unit

            is PillState.Idle -> {
                container.alpha = 0.85f
                container.gravity = Gravity.CENTER
                container.setPadding(0, 0, 0, 0)
                container.minimumWidth = dp(56)
                container.minimumHeight = dp(56)
                container.background = idleSquareBackground()
                container.addView(idleMicIcon)
            }

            is PillState.EdgeTab -> {
                container.alpha = 0.88f
                container.gravity = Gravity.CENTER
                container.setPadding(0, 0, 0, 0)
                container.minimumWidth = dp(28)
                container.minimumHeight = dp(56)
                container.background = edgeTabBackground(dockSide)
                container.addView(edgeHandleBar)
            }

            is PillState.LoadingModel -> {
                container.alpha = 0.96f
                container.gravity = Gravity.CENTER_VERTICAL
                container.setPadding(dp(8), dp(6), dp(8), dp(6))
                container.minimumWidth = dp(56)
                container.minimumHeight = dp(56)
                container.background = pillBackground(borderColor = COLOR_AMBER)

                rmsDot.visibility = View.VISIBLE
                rmsDot.scaleX = 1f
                rmsDot.scaleY = 1f
                rmsDot.background = circleDrawable(COLOR_AMBER)
                previewLabel.text = "Loading model…"

                if (dockSide == DockSide.RIGHT) {
                    container.addView(cancelBtn)
                    container.addView(contentCluster)
                } else {
                    container.addView(contentCluster)
                    container.addView(cancelBtn)
                }
            }

            is PillState.Listening -> {
                container.alpha = 0.98f
                container.gravity = Gravity.CENTER_VERTICAL
                container.setPadding(dp(6), dp(6), dp(6), dp(6))
                container.minimumWidth = dp(56)
                container.minimumHeight = dp(56)
                container.background = pillBackground(borderColor = COLOR_CORAL)

                rmsDot.visibility = View.VISIBLE
                rmsDot.background = circleDrawable(COLOR_CORAL)
                val scale = 1.0f + (state.rms * 3.5f).coerceIn(0f, 0.5f)
                rmsDot.scaleX = scale
                rmsDot.scaleY = scale
                previewLabel.text = state.preview.ifBlank { "Listening…" }

                // Expand AWAY from docked edge so Stop stays under the user's thumb.
                if (dockSide == DockSide.RIGHT) {
                    container.addView(cancelBtn)
                    container.addView(contentCluster)
                    container.addView(stopBtn)
                } else {
                    container.addView(stopBtn)
                    container.addView(contentCluster)
                    container.addView(cancelBtn)
                }
            }

            is PillState.Finalizing -> {
                container.alpha = 0.96f
                container.gravity = Gravity.CENTER_VERTICAL
                container.setPadding(dp(12), dp(6), dp(12), dp(6))
                container.minimumWidth = dp(56)
                container.minimumHeight = dp(56)
                container.background = pillBackground(borderColor = COLOR_MINT)

                rmsDot.visibility = View.VISIBLE
                rmsDot.scaleX = 1f
                rmsDot.scaleY = 1f
                rmsDot.background = circleDrawable(COLOR_MINT)
                previewLabel.text = "Finishing…"
                container.addView(contentCluster)
            }

            is PillState.AutoFixChip -> {
                container.alpha = 0.98f
                container.gravity = Gravity.CENTER_VERTICAL
                container.setPadding(dp(12), dp(6), dp(10), dp(6))
                container.minimumWidth = dp(56)
                container.minimumHeight = dp(56)
                container.background = pillBackground(borderColor = COLOR_MINT)

                rmsDot.visibility = View.GONE
                previewLabel.text = "${state.autoFix.heard} → ${state.autoFix.replacedWith}"
                chipPrimaryBtn.text = "Undo"
                chipPrimaryBtn.setOnClickListener { onUndoAutoFix() }
                chipSecondaryBtn.text = "Ignore"
                chipSecondaryBtn.setOnClickListener { onIgnoreAutoFix() }

                container.addView(contentCluster)
                container.addView(chipPrimaryBtn)
                container.addView(chipSecondaryBtn)
            }

            is PillState.Error -> {
                container.alpha = 0.96f
                container.gravity = Gravity.CENTER_VERTICAL
                container.setPadding(dp(12), dp(6), dp(12), dp(6))
                container.minimumWidth = dp(56)
                container.minimumHeight = dp(56)
                container.background = pillBackground(borderColor = COLOR_CORAL)

                rmsDot.visibility = View.VISIBLE
                rmsDot.scaleX = 1f
                rmsDot.scaleY = 1f
                rmsDot.background = circleDrawable(COLOR_CORAL)
                previewLabel.text = state.message
                container.addView(contentCluster)
            }
        }
    }

    private fun applyWindowLayout(animatedY: Boolean) {
        val view = rootView ?: return
        val params = layoutParams ?: return
        val desiredHeight = dp(56)
        val desiredWidth = when (currentState) {
            is PillState.Idle -> dp(56)
            is PillState.EdgeTab -> dp(28)
            else -> WindowManager.LayoutParams.WRAP_CONTENT
        }
        params.width = desiredWidth
        params.height = desiredHeight
        params.gravity = gravityForDockSide(dockSide)
        params.x = edgeMarginForState(currentState)
        params.y = computeEffectiveY(desiredHeight)
        if (isAttached) {
            runCatching { windowManager.updateViewLayout(view, params) }
        }
        @Suppress("UNUSED_EXPRESSION")
        animatedY
    }

    private fun computeEffectiveY(overlayHeightPx: Int): Int {
        val metrics = context.resources.displayMetrics
        return OverlayGeometry.computeEffectiveY(
            savedY = savedY,
            overlayHeightPx = overlayHeightPx,
            screenHeightPx = metrics.heightPixels,
            topInsetPx = dp(24),
            bottomInsetPx = dp(20),
            imeTopPx = currentImeTopPx,
            imeGapPx = dp(12),
        )
    }

    private fun showDismissTarget() {
        if (dismissTargetAttached) return
        val circle = TextView(context).apply {
            text = "✕"
            gravity = Gravity.CENTER
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 20f)
            typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
            background = dismissCircleDrawable(highlighted = false)
            layoutParams = FrameLayout.LayoutParams(dp(56), dp(56), Gravity.CENTER)
        }
        val frame = FrameLayout(context).apply {
            addView(circle)
        }
        val params = WindowManager.LayoutParams(
            dp(64),
            dp(64),
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL
            y = dp(36)
        }
        dismissTargetView = frame
        dismissTargetCircle = circle
        runCatching {
            windowManager.addView(frame, params)
            dismissTargetAttached = true
        }
    }

    private fun highlightDismissTarget(highlighted: Boolean) {
        val circle = dismissTargetCircle ?: return
        circle.background = dismissCircleDrawable(highlighted)
        val scale = if (highlighted) 1.15f else 1.0f
        circle.scaleX = scale
        circle.scaleY = scale
    }

    private fun hideDismissTarget() {
        val view = dismissTargetView
        if (dismissTargetAttached && view != null) {
            runCatching { windowManager.removeView(view) }
        }
        dismissTargetAttached = false
        dismissTargetView = null
        dismissTargetCircle = null
    }

    private fun gravityForDockSide(side: DockSide): Int =
        if (side == DockSide.LEFT) Gravity.TOP or Gravity.START else Gravity.TOP or Gravity.END

    private fun edgeMarginForState(state: PillState): Int = when (state) {
        is PillState.EdgeTab -> 0
        else -> dp(12)
    }

    private fun idleSquareBackground(): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(16).toFloat()
        setColor(COLOR_PILL_BG)
        setStroke(dp(1), COLOR_MINT)
    }

    private fun edgeTabBackground(side: DockSide): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        val r = dp(14).toFloat()
        cornerRadii = if (side == DockSide.RIGHT) {
            floatArrayOf(r, r, 0f, 0f, 0f, 0f, r, r)
        } else {
            floatArrayOf(0f, 0f, r, r, r, r, 0f, 0f)
        }
        setColor(COLOR_PILL_BG)
        setStroke(dp(1), COLOR_MINT_SUBTLE)
    }

    private fun pillBackground(borderColor: Int): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(18).toFloat()
        setColor(COLOR_PILL_BG)
        setStroke(dp(1), borderColor)
    }

    private fun squareButtonBackground(fillColor: Int, borderColor: Int): GradientDrawable =
        GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(12).toFloat()
            setColor(fillColor)
            setStroke(dp(1), borderColor)
        }

    private fun chipButtonBackground(fillColor: Int): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(12).toFloat()
        setColor(fillColor)
    }

    private fun circleDrawable(fillColor: Int): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.OVAL
        setColor(fillColor)
    }

    private fun dismissCircleDrawable(highlighted: Boolean): GradientDrawable =
        GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(if (highlighted) COLOR_CORAL else COLOR_DISMISS_BG)
            setStroke(dp(2), if (highlighted) COLOR_TEXT_PRIMARY else COLOR_CORAL)
        }

    private fun dp(value: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            context.resources.displayMetrics,
        ).toInt()

    companion object {
        private val COLOR_PILL_BG = Color.parseColor("#EE141418")
        private val COLOR_BORDER = Color.parseColor("#32323D")
        private val COLOR_CHIP_BG = Color.parseColor("#2A2A35")
        private val COLOR_STOP_BG = Color.parseColor("#3D1E24")
        private val COLOR_DISMISS_BG = Color.parseColor("#CC1A1A22")
        private val COLOR_TEXT_PRIMARY = Color.parseColor("#F5F5FA")
        private val COLOR_TEXT_MUTED = Color.parseColor("#B6B6C6")
        private val COLOR_MINT = Color.parseColor("#7CE7B6")
        private val COLOR_MINT_SUBTLE = Color.parseColor("#887CE7B6")
        private val COLOR_CORAL = Color.parseColor("#FF6B6B")
        private val COLOR_AMBER = Color.parseColor("#F5C26B")
    }
}
