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
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.abs

/**
 * Sleek dark floating dictation pill matching Windows TinyQuill, rendered via
 * TYPE_APPLICATION_OVERLAY + FLAG_NOT_FOCUSABLE so it never steals text focus.
 */
class FloatingPillOverlay(
    private val context: Context,
    private val onTapStartOrStop: () -> Unit,
    private val onHoldStart: () -> Unit,
    private val onHoldStop: () -> Unit,
    private val onCancel: () -> Unit,
    private val onUndoAutoFix: () -> Unit,
    private val onIgnoreAutoFix: () -> Unit,
    private val isHoldToTalkEnabled: () -> Boolean,
) {
    private val windowManager = context.getSystemService(WindowManager::class.java)
    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop
    private var rootView: LinearLayout? = null
    private var layoutParams: WindowManager.LayoutParams? = null
    private var isAttached = false
    private var currentState: PillState = PillState.Hidden

    private var savedY = dp(180)
    private var savedX = dp(12)

    private lateinit var dotView: View
    private lateinit var primaryLabel: TextView
    private lateinit var actionPrimaryBtn: TextView
    private lateinit var actionSecondaryBtn: TextView

    fun render(state: PillState) {
        currentState = state
        if (state is PillState.Hidden) {
            detach()
            return
        }
        if (!Settings.canDrawOverlays(context)) {
            detach()
            return
        }
        ensureAttached()
        bindState(state)
    }

    fun detach() {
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
            setPadding(dp(12), dp(8), dp(12), dp(8))
            elevation = dp(8).toFloat()
            background = pillBackground(borderColor = COLOR_BORDER)
        }

        dotView = View(context).apply {
            layoutParams = LinearLayout.LayoutParams(dp(10), dp(10)).apply {
                marginEnd = dp(8)
            }
            background = circleDrawable(COLOR_MINT)
        }

        primaryLabel = TextView(context).apply {
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.START
            maxWidth = dp(210)
        }

        actionPrimaryBtn = TextView(context).apply {
            setTextColor(COLOR_TEXT_PRIMARY)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create("sans-serif-medium", Typeface.BOLD)
            setPadding(dp(10), dp(4), dp(10), dp(4))
            background = chipButtonBackground(COLOR_CHIP_BG)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                marginStart = dp(8)
            }
        }

        actionSecondaryBtn = TextView(context).apply {
            setTextColor(COLOR_TEXT_MUTED)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            setPadding(dp(8), dp(4), dp(8), dp(4))
            background = chipButtonBackground(COLOR_CHIP_BG)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                marginStart = dp(6)
            }
        }

        container.addView(dotView)
        container.addView(primaryLabel)
        container.addView(actionPrimaryBtn)
        container.addView(actionSecondaryBtn)

        attachDragAndTapListener(container)

        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.END
            x = savedX
            y = savedY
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

        view.setOnTouchListener { _, event ->
            val params = layoutParams ?: return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downRawX = event.rawX
                    downRawY = event.rawY
                    startX = params.x
                    startY = params.y
                    dragged = false
                    holdActive = false
                    if (isHoldToTalkEnabled() &&
                        (currentState is PillState.Idle || currentState is PillState.EdgeTab)
                    ) {
                        holdActive = true
                        onHoldStart()
                    }
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - downRawX
                    val dy = event.rawY - downRawY
                    if (!dragged && (abs(dx) > touchSlop || abs(dy) > touchSlop)) {
                        dragged = true
                    }
                    if (dragged && !holdActive) {
                        // Gravity is TOP|END so positive dx moves left (reduces x).
                        params.x = (startX - dx.toInt()).coerceAtLeast(0)
                        params.y = (startY + dy.toInt()).coerceAtLeast(dp(24))
                        savedX = params.x
                        savedY = params.y
                        runCatching { windowManager.updateViewLayout(view, params) }
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    if (holdActive) {
                        holdActive = false
                        onHoldStop()
                    } else if (!dragged && event.actionMasked == MotionEvent.ACTION_UP) {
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
        when (state) {
            is PillState.Hidden -> Unit
            is PillState.EdgeTab -> {
                container.setPadding(dp(8), dp(10), dp(8), dp(10))
                container.background = pillBackground(borderColor = COLOR_BORDER)
                dotView.visibility = View.VISIBLE
                dotView.background = circleDrawable(COLOR_MINT)
                primaryLabel.visibility = View.GONE
                actionPrimaryBtn.visibility = View.GONE
                actionSecondaryBtn.visibility = View.GONE
                snapToEdge()
            }
            is PillState.Idle -> {
                container.setPadding(dp(12), dp(8), dp(12), dp(8))
                container.background = pillBackground(borderColor = COLOR_BORDER)
                dotView.visibility = View.VISIBLE
                dotView.background = circleDrawable(COLOR_MINT)
                primaryLabel.visibility = View.VISIBLE
                primaryLabel.text = if (isHoldToTalkEnabled()) "Hold" else "Dictate"
                actionPrimaryBtn.visibility = View.GONE
                actionSecondaryBtn.visibility = View.GONE
            }
            is PillState.LoadingModel -> {
                container.setPadding(dp(12), dp(8), dp(12), dp(8))
                container.background = pillBackground(borderColor = COLOR_AMBER)
                dotView.visibility = View.VISIBLE
                dotView.background = circleDrawable(COLOR_AMBER)
                primaryLabel.visibility = View.VISIBLE
                primaryLabel.text = "Loading model…"
                actionPrimaryBtn.visibility = View.GONE
                actionSecondaryBtn.visibility = View.VISIBLE
                actionSecondaryBtn.text = "✕"
                actionSecondaryBtn.setOnClickListener { onCancel() }
            }
            is PillState.Listening -> {
                container.setPadding(dp(12), dp(8), dp(10), dp(8))
                container.background = pillBackground(borderColor = COLOR_CORAL)
                dotView.visibility = View.VISIBLE
                dotView.background = circleDrawable(COLOR_CORAL)
                val scale = (1.0f + (state.rms * 3.5f).coerceIn(0f, 0.45f))
                dotView.scaleX = scale
                dotView.scaleY = scale
                primaryLabel.visibility = View.VISIBLE
                primaryLabel.text = state.preview.ifBlank { "Listening…" }
                actionPrimaryBtn.visibility = View.VISIBLE
                actionPrimaryBtn.text = "Stop"
                actionPrimaryBtn.setOnClickListener { onTapStartOrStop() }
                actionSecondaryBtn.visibility = View.VISIBLE
                actionSecondaryBtn.text = "✕"
                actionSecondaryBtn.setOnClickListener { onCancel() }
            }
            is PillState.Finalizing -> {
                container.setPadding(dp(12), dp(8), dp(12), dp(8))
                container.background = pillBackground(borderColor = COLOR_MINT)
                dotView.visibility = View.VISIBLE
                dotView.scaleX = 1f
                dotView.scaleY = 1f
                dotView.background = circleDrawable(COLOR_MINT)
                primaryLabel.visibility = View.VISIBLE
                primaryLabel.text = "Finishing…"
                actionPrimaryBtn.visibility = View.GONE
                actionSecondaryBtn.visibility = View.GONE
            }
            is PillState.AutoFixChip -> {
                container.setPadding(dp(12), dp(8), dp(10), dp(8))
                container.background = pillBackground(borderColor = COLOR_MINT)
                dotView.visibility = View.GONE
                primaryLabel.visibility = View.VISIBLE
                primaryLabel.text = "${state.autoFix.heard} → ${state.autoFix.replacedWith}"
                actionPrimaryBtn.visibility = View.VISIBLE
                actionPrimaryBtn.text = "Undo"
                actionPrimaryBtn.setOnClickListener { onUndoAutoFix() }
                actionSecondaryBtn.visibility = View.VISIBLE
                actionSecondaryBtn.text = "Ignore"
                actionSecondaryBtn.setOnClickListener { onIgnoreAutoFix() }
            }
            is PillState.Error -> {
                container.setPadding(dp(12), dp(8), dp(12), dp(8))
                container.background = pillBackground(borderColor = COLOR_CORAL)
                dotView.visibility = View.VISIBLE
                dotView.scaleX = 1f
                dotView.scaleY = 1f
                dotView.background = circleDrawable(COLOR_CORAL)
                primaryLabel.visibility = View.VISIBLE
                primaryLabel.text = state.message
                actionPrimaryBtn.visibility = View.GONE
                actionSecondaryBtn.visibility = View.GONE
            }
        }
    }

    private fun snapToEdge() {
        val view = rootView ?: return
        val params = layoutParams ?: return
        params.x = 0
        savedX = 0
        if (isAttached) {
            runCatching { windowManager.updateViewLayout(view, params) }
        }
    }

    private fun pillBackground(borderColor: Int): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(24).toFloat()
        setColor(COLOR_PILL_BG)
        setStroke(dp(1), borderColor)
    }

    private fun chipButtonBackground(fillColor: Int): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(14).toFloat()
        setColor(fillColor)
    }

    private fun circleDrawable(fillColor: Int): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.OVAL
        setColor(fillColor)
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
        private val COLOR_TEXT_PRIMARY = Color.parseColor("#F5F5FA")
        private val COLOR_TEXT_MUTED = Color.parseColor("#B6B6C6")
        private val COLOR_MINT = Color.parseColor("#7CE7B6")
        private val COLOR_CORAL = Color.parseColor("#FF6B6B")
        private val COLOR_AMBER = Color.parseColor("#F5C26B")
    }
}
