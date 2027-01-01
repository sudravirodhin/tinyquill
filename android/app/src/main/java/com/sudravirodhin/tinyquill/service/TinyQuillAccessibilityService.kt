package com.sudravirodhin.tinyquill.service

import android.accessibilityservice.AccessibilityService
import android.content.ClipData
import android.content.ClipboardManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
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

    override fun onServiceConnected() {
        super.onServiceConnected()
        activeInstance = this

        val app = application as TinyQuillApplication
        val pillOverlay = FloatingPillOverlay(
            context = this,
            onTapStartOrStop = { app.dictationController.toggleDictation() },
            onHoldStart = { app.dictationController.startDictation() },
            onHoldStop = { app.dictationController.stopDictation() },
            onCancel = { app.dictationController.cancelDictation() },
            onUndoAutoFix = { app.dictationController.undoAutoFix() },
            onIgnoreAutoFix = { app.dictationController.ignoreAutoFix() },
            isHoldToTalkEnabled = { app.settingsStore.settings.value.holdToTalk },
        )
        overlay = pillOverlay

        uiScope.launch {
            app.dictationController.pillState.collect { state ->
                pillOverlay.render(state)
            }
        }

        // Sync initial resting state (e.g. if alwaysShowEdgeTab is enabled)
        app.dictationController.updateFocusState(
            hasEditableFocus = false,
            isSensitiveField = false,
        )
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        if (event == null) return
        val pkg = event.packageName?.toString()
        if (!pkg.isNullOrBlank()) {
            currentPackageName = pkg
        }

        val app = application as TinyQuillApplication
        val excluded = app.settingsStore.settings.value.excludedPackages

        when (event.eventType) {
            AccessibilityEvent.TYPE_VIEW_FOCUSED,
            AccessibilityEvent.TYPE_VIEW_TEXT_SELECTION_CHANGED,
            -> {
                val source = event.source ?: findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                evaluateFocusedNode(source, excluded)
            }
            AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED -> {
                if (pkg != null && pkg in excluded) {
                    clearLastEditableNode()
                    app.dictationController.updateFocusState(
                        hasEditableFocus = false,
                        isSensitiveField = true,
                    )
                } else {
                    val focused = findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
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

    private fun evaluateFocusedNode(
        node: AccessibilityNodeInfo?,
        excludedPackages: Set<String>,
    ) {
        val app = application as TinyQuillApplication
        val pkg = node?.packageName?.toString() ?: currentPackageName

        if (node == null || !node.isEditable) {
            val excludedApp = !pkg.isNullOrBlank() && pkg in excludedPackages
            clearLastEditableNode()
            app.dictationController.updateFocusState(
                hasEditableFocus = false,
                isSensitiveField = excludedApp,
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
            app.dictationController.updateFocusState(
                hasEditableFocus = false,
                isSensitiveField = true,
            )
        } else {
            replaceLastEditableNode(node)
            app.dictationController.updateFocusState(
                hasEditableFocus = true,
                isSensitiveField = false,
            )
        }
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

        // Path 1: ACTION_SET_TEXT (cursor-aware splice, zero clipboard touch)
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

    private fun resolveEditableTarget(): AccessibilityNodeInfo? {
        val live = findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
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

        @Volatile
        var activeInstance: TinyQuillAccessibilityService? = null
            private set
    }
}
