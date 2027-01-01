package com.sudravirodhin.tinyquill.service

import android.accessibilityservice.AccessibilityService
import android.content.ClipData
import android.content.ClipboardManager
import android.content.res.Configuration
import android.graphics.Rect
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import android.widget.Toast
import com.sudravirodhin.tinyquill.R
import com.sudravirodhin.tinyquill.TinyQuillApplication
import com.sudravirodhin.tinyquill.engine.InsertionOutcome
import com.sudravirodhin.tinyquill.overlay.FloatingPillOverlay
import com.sudravirodhin.tinyquill.settings.AppSettings
import com.sudravirodhin.tinyquill.text.SensitiveFieldDetector
import com.sudravirodhin.tinyquill.text.TextFormatting
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

class TinyQuillAccessibilityService : AccessibilityService() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private var overlay: FloatingPillOverlay? = null
    private var lastEditableNode: AccessibilityNodeInfo? = null
    private var currentPackageName: String? = null
    private var currentFieldKey: String? = null
    private var dismissedFieldKey: String? = null

    override fun onServiceConnected() {
        super.onServiceConnected()
        activeInstance = this

        val app = application as TinyQuillApplication
        val initialSettings = app.settingsStore.settings.value
        val pillOverlay = FloatingPillOverlay(
            context = this,
            initialDockSide = initialSettings.dockSide,
            initialSavedY = initialSettings.overlaySavedY,
            onTapStartOrStop = { app.dictationController.toggleDictation() },
            onHoldStart = { app.dictationController.startDictation() },
            onHoldStop = { app.dictationController.stopDictation() },
            onCancel = { app.dictationController.cancelDictation() },
            onUndoAutoFix = { app.dictationController.undoAutoFix() },
            onIgnoreAutoFix = { app.dictationController.ignoreAutoFix() },
            onDismissForCurrentField = {
                dismissedFieldKey = currentFieldKey ?: NON_FIELD_DISMISS_KEY
                app.dictationController.dismissForCurrentField()
            },
            onPositionChanged = { side, savedY ->
                app.settingsStore.updateOverlayPosition(side, savedY)
            },
            isHoldToTalkEnabled = { app.settingsStore.settings.value.holdToTalk },
        )
        overlay = pillOverlay

        uiScope.launch {
            app.dictationController.pillState.collect { state ->
                pillOverlay.render(state)
            }
        }

        uiScope.launch {
            app.settingsStore.settings.collect { settings ->
                pillOverlay.updateSavedPosition(settings.dockSide, settings.overlaySavedY)
            }
        }

        // Sync initial resting state and IME bounds
        app.dictationController.updateFocusState(
            hasEditableFocus = false,
            isSensitiveField = false,
            dismissedForCurrentField = false,
        )
        refreshImeBounds()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        overlay?.onConfigurationChanged()
        refreshImeBounds()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        if (event == null) return
        val pkg = event.packageName?.toString()
        val appSwitched = !pkg.isNullOrBlank() && pkg != currentPackageName && pkg != packageName
        if (!pkg.isNullOrBlank() && pkg != packageName) {
            currentPackageName = pkg
        }
        if (appSwitched) {
            dismissedFieldKey = null
        }

        val app = application as TinyQuillApplication
        val excluded = app.settingsStore.settings.value.excludedPackages

        when (event.eventType) {
            AccessibilityEvent.TYPE_WINDOWS_CHANGED -> {
                refreshImeBounds()
                val focused = findFocusedInputNode()
                if (focused != null) {
                    evaluateFocusedNode(focused, excluded)
                }
            }
            AccessibilityEvent.TYPE_VIEW_FOCUSED,
            AccessibilityEvent.TYPE_VIEW_TEXT_SELECTION_CHANGED,
            -> {
                refreshImeBounds()
                val source = event.source ?: findFocusedInputNode()
                evaluateFocusedNode(source, excluded)
            }
            AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED -> {
                refreshImeBounds()
                if (pkg != null && pkg in excluded) {
                    clearLastEditableNode()
                    currentFieldKey = null
                    app.dictationController.updateFocusState(
                        hasEditableFocus = false,
                        isSensitiveField = true,
                        dismissedForCurrentField = false,
                    )
                } else {
                    val focused = findFocusedInputNode()
                    evaluateFocusedNode(focused, excluded)
                }
            }
        }
    }

    override fun onInterrupt() {
        // No-op
    }

    override fun onDestroy() {
        activeInstance = null
        clearLastEditableNode()
        overlay?.detach()
        overlay = null
        uiScope.cancel()
        super.onDestroy()
    }

    private fun refreshImeBounds() {
        val currentOverlay = overlay ?: return
        val imeTop = findImeTopPx()
        currentOverlay.updateImeBounds(imeTop)
    }

    private fun findImeTopPx(): Int? {
        val windowList = runCatching { windows }.getOrNull() ?: return null
        val rect = Rect()
        var bestTop: Int? = null
        for (win in windowList) {
            if (win.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD) {
                win.getBoundsInScreen(rect)
                if (rect.height() > 0 && rect.top > 0) {
                    bestTop = if (bestTop == null) rect.top else minOf(bestTop, rect.top)
                }
            }
        }
        return bestTop
    }

    private fun evaluateFocusedNode(
        node: AccessibilityNodeInfo?,
        excludedPackages: Set<String>,
    ) {
        val app = application as TinyQuillApplication
        val pkg = node?.packageName?.toString() ?: currentPackageName

        if (node == null || !node.isEditable) {
            val excludedApp = !pkg.isNullOrBlank() && pkg in excludedPackages
            clearLastEditableNode()
            currentFieldKey = null
            val dismissed = dismissedFieldKey == NON_FIELD_DISMISS_KEY
            app.dictationController.updateFocusState(
                hasEditableFocus = false,
                isSensitiveField = excludedApp,
                dismissedForCurrentField = dismissed,
            )
            return
        }

        val sensitive = SensitiveFieldDetector.isSensitive(
            isPassword = node.isPassword,
            inputType = node.inputType,
            packageName = pkg,
            excludedPackages = excludedPackages,
            hintText = node.hintText,
        )

        if (sensitive) {
            clearLastEditableNode()
            currentFieldKey = null
            app.dictationController.updateFocusState(
                hasEditableFocus = false,
                isSensitiveField = true,
                dismissedForCurrentField = false,
            )
        } else {
            val fieldKey = buildFieldKey(node, pkg)
            if (fieldKey != currentFieldKey && dismissedFieldKey != null && dismissedFieldKey != fieldKey) {
                // Focused a different text field: automatically re-show the overlay.
                dismissedFieldKey = null
            }
            currentFieldKey = fieldKey
            replaceLastEditableNode(node)
            val dismissed = dismissedFieldKey == fieldKey
            app.dictationController.updateFocusState(
                hasEditableFocus = true,
                isSensitiveField = false,
                dismissedForCurrentField = dismissed,
            )
        }
    }

    private fun buildFieldKey(node: AccessibilityNodeInfo, pkg: String?): String {
        val resName = node.viewIdResourceName.orEmpty()
        val cls = node.className?.toString().orEmpty()
        val hint = node.hintText?.toString().orEmpty()
        return "${pkg.orEmpty()}|${node.windowId}|$resName|$cls|$hint"
    }

    /**
     * Injects dictated text into the currently focused editable field:
     * 1. ACTION_SET_TEXT with cursor-aware splice (zero clipboard touch).
     * 2. Fallback: Clipboard snapshot + ACTION_PASTE + 300 ms restore.
     * 3. Failure fallback: copy to clipboard + toast.
     */
    fun injectText(dictatedText: String, settings: AppSettings): InsertionOutcome {
        val target = resolveEditableTarget()
        if (target == null) {
            copyFallbackWithToast(dictatedText)
            return InsertionOutcome(inserted = false, insertedText = dictatedText)
        }

        val existingText = extractRealText(target)
        val selStart = target.textSelectionStart
        val selEnd = target.textSelectionEnd

        val splice = TextFormatting.spliceAtCursor(
            existingText = existingText,
            selStart = selStart,
            selEnd = selEnd,
            dictatedText = dictatedText,
            autoLeadingSpace = settings.autoLeadingSpace,
            trailingSpace = settings.trailingSpace,
        )

        val className = target.className?.toString().orEmpty()
        val preferPasteForWebView = className.contains("WebView", ignoreCase = true) &&
            existingText.isNotEmpty()

        // Path 1: ACTION_SET_TEXT (cursor-aware splice, zero clipboard touch)
        if (!preferPasteForWebView) {
            val setTextArgs = Bundle().apply {
                putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, splice.newText)
            }
            val setOk = runCatching {
                target.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, setTextArgs)
            }.getOrDefault(false)

            if (setOk) {
                val selArgs = Bundle().apply {
                    putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, splice.newCursorPos)
                    putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, splice.newCursorPos)
                }
                runCatching {
                    target.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, selArgs)
                }
                return InsertionOutcome(
                    inserted = true,
                    previousText = existingText,
                    insertedText = splice.insertedText,
                )
            }
        }

        // Path 2: Clipboard + ACTION_PASTE + 300 ms restore fallback
        val pasteText = if (splice.insertedText.isNotEmpty()) {
            splice.insertedText
        } else {
            TextFormatting.formatForStandaloneInsert(dictatedText, settings.trailingSpace)
        }

        val clipboard = getSystemService(ClipboardManager::class.java)
        val previousClip: ClipData? = if (settings.restoreClipboard) {
            runCatching { clipboard?.primaryClip }.getOrNull()
        } else {
            null
        }

        clipboard?.setPrimaryClip(ClipData.newPlainText("TinyQuill", pasteText))
        val pasteOk = runCatching {
            target.performAction(AccessibilityNodeInfo.ACTION_PASTE)
        }.getOrDefault(false)

        if (pasteOk) {
            if (settings.restoreClipboard && previousClip != null) {
                mainHandler.postDelayed(
                    {
                        runCatching { clipboard?.setPrimaryClip(previousClip) }
                    },
                    CLIPBOARD_RESTORE_DELAY_MS,
                )
            }
            return InsertionOutcome(
                inserted = true,
                previousText = existingText,
                insertedText = pasteText,
            )
        }

        // Path 3: Both failed — keep text on clipboard and notify user
        showCopiedToast()
        return InsertionOutcome(inserted = false, insertedText = pasteText)
    }

    fun restorePreviousText(previousText: String): Boolean {
        val target = resolveEditableTarget() ?: return false
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, previousText)
        }
        return runCatching {
            target.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
        }.getOrDefault(false)
    }

    private fun findFocusedInputNode(): AccessibilityNodeInfo? {
        val direct = runCatching { findFocus(AccessibilityNodeInfo.FOCUS_INPUT) }.getOrNull()
        if (direct != null) return direct
        // WebView / Chromium / Discord sometimes only expose input focus via rootInActiveWindow
        return runCatching { rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT) }.getOrNull()
    }

    private fun resolveEditableTarget(): AccessibilityNodeInfo? {
        val live = findFocusedInputNode()
        if (live != null && live.isEditable) {
            replaceLastEditableNode(live)
            return live
        }
        val cached = lastEditableNode
        if (cached != null && runCatching { cached.refresh() }.getOrDefault(false) && cached.isEditable) {
            return cached
        }
        return null
    }

    private fun extractRealText(node: AccessibilityNodeInfo): String {
        val raw = node.text?.toString() ?: return ""
        val hint = node.hintText?.toString()
        // Some legacy EditTexts report hint as text when showing hint text
        return if (node.isShowingHintText || (hint != null && raw == hint && node.textSelectionStart <= 0)) {
            ""
        } else {
            raw
        }
    }

    private fun copyFallbackWithToast(text: String) {
        mainHandler.post {
            val clipboard = getSystemService(ClipboardManager::class.java)
            clipboard?.setPrimaryClip(ClipData.newPlainText("TinyQuill", text))
            showCopiedToast()
        }
    }

    private fun showCopiedToast() {
        mainHandler.post {
            Toast.makeText(
                this,
                getString(R.string.toast_copied_fallback),
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    private fun replaceLastEditableNode(node: AccessibilityNodeInfo) {
        lastEditableNode = node
    }

    private fun clearLastEditableNode() {
        lastEditableNode = null
    }

    companion object {
        private const val CLIPBOARD_RESTORE_DELAY_MS = 300L
        private const val NON_FIELD_DISMISS_KEY = "__non_field_edge_tab__"

        @Volatile
        var activeInstance: TinyQuillAccessibilityService? = null
            private set
    }
}
