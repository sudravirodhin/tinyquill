package com.sudravirodhin.tinyquill.service

import android.accessibilityservice.AccessibilityService
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.res.Configuration
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import android.widget.Toast
import com.sudravirodhin.tinyquill.R
import com.sudravirodhin.tinyquill.TinyQuillApplication
import com.sudravirodhin.tinyquill.engine.InsertionOutcome
import com.sudravirodhin.tinyquill.overlay.FloatingPillOverlay
import com.sudravirodhin.tinyquill.settings.AppSettings
import com.sudravirodhin.tinyquill.text.ClipboardPrivacyPolicy
import com.sudravirodhin.tinyquill.text.CursorSpliceResult
import com.sudravirodhin.tinyquill.text.InsertionStrategy
import com.sudravirodhin.tinyquill.text.PostPasteClipboardAction
import com.sudravirodhin.tinyquill.text.SensitiveFieldDetector
import com.sudravirodhin.tinyquill.text.TextFormatting
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

class TinyQuillAccessibilityService : AccessibilityService() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private var overlay: FloatingPillOverlay? = null
    private var lastEditableNode: AccessibilityNodeInfo? = null
    private var currentPackageName: String? = null
    private var currentFieldKey: String? = null
    private var dismissedFieldKey: String? = null
    private val focusReprobeRunnable = Runnable { reprobeFocusNow() }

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
        // Ignore focus churn from our own floating overlay or soft keyboard window.
        if (pkg == packageName || isImeWindow(event.windowId)) {
            return
        }
        val appSwitched = !pkg.isNullOrBlank() && pkg != currentPackageName
        if (!pkg.isNullOrBlank()) {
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
                if (findImeTopPx() != null) {
                    scheduleFocusReprobe()
                }
            }
            AccessibilityEvent.TYPE_VIEW_CLICKED -> {
                refreshImeBounds()
                val source = event.source ?: findFocusedInputNode()
                evaluateFocusedNode(source, excluded)
                scheduleFocusReprobe()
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
        mainHandler.removeCallbacks(focusReprobeRunnable)
        clearLastEditableNode()
        overlay?.detach()
        overlay = null
        uiScope.cancel()
        super.onDestroy()
    }

    private fun scheduleFocusReprobe() {
        mainHandler.removeCallbacks(focusReprobeRunnable)
        mainHandler.postDelayed(focusReprobeRunnable, FOCUS_REPROBE_DELAY_MS)
    }

    private fun reprobeFocusNow() {
        refreshImeBounds()
        val app = application as TinyQuillApplication
        val excluded = app.settingsStore.settings.value.excludedPackages
        val focused = resolveEditableNode(findFocusedInputNode(), currentPackageName)
        if (focused != null) {
            evaluateFocusedNode(focused, excluded)
        }
    }

    private fun isImeWindow(windowId: Int): Boolean {
        if (windowId < 0) return false
        val windowList = runCatching { windows }.getOrNull() ?: return false
        return windowList.any {
            it.id == windowId && it.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD
        }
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
        candidate: AccessibilityNodeInfo?,
        excludedPackages: Set<String>,
    ) {
        val app = application as TinyQuillApplication
        val pkg = candidate?.packageName?.toString() ?: currentPackageName
        val node = resolveEditableNode(candidate, pkg)

        if (node == null) {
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

        val resolvedPkg = node.packageName?.toString() ?: pkg
        val sensitive = SensitiveFieldDetector.isSensitive(
            isPassword = node.isPassword,
            inputType = node.inputType,
            packageName = resolvedPkg,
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
            val fieldKey = buildFieldKey(node, resolvedPkg)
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

    private fun isEditableNode(node: AccessibilityNodeInfo): Boolean =
        node.isEditable || (node.isFocused && supportsTextEditAction(node))

    private fun supportsTextEditAction(node: AccessibilityNodeInfo): Boolean {
        val actions = node.actionList ?: return false
        return actions.any {
            it.id == AccessibilityNodeInfo.ACTION_SET_TEXT ||
                it.id == AccessibilityNodeInfo.ACTION_PASTE
        }
    }

    private fun findEditableSelfOrAncestor(start: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        if (isEditableNode(start)) return start
        var cursor = runCatching { start.parent }.getOrNull()
        repeat(4) {
            val node = cursor ?: return null
            if (isEditableNode(node)) return node
            cursor = runCatching { node.parent }.getOrNull()
        }
        return null
    }

    private fun findFocusedEditableDescendant(root: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        val queue = ArrayDeque<Pair<AccessibilityNodeInfo, Int>>()
        queue.addLast(root to 0)
        var visited = 0
        while (queue.isNotEmpty() && visited < MAX_DESCENDANT_VISITS) {
            val (node, depth) = queue.removeFirst()
            visited++
            if (depth > 0 && node.isFocused && isEditableNode(node)) {
                return node
            }
            if (depth < MAX_DESCENDANT_DEPTH) {
                val count = node.childCount
                for (i in 0 until count) {
                    val child = runCatching { node.getChild(i) }.getOrNull() ?: continue
                    queue.addLast(child to depth + 1)
                }
            }
        }
        return null
    }

    private fun resolveEditableNode(
        candidate: AccessibilityNodeInfo?,
        pkg: String?,
    ): AccessibilityNodeInfo? {
        if (candidate != null) {
            findEditableSelfOrAncestor(candidate)?.let { return it }
        }
        val focused = findFocusedInputNode()
        if (focused != null) {
            findEditableSelfOrAncestor(focused)?.let { return it }
        }
        val cls = candidate?.className?.toString()
        val isWebContext = InsertionStrategy.isBrowserPackage(pkg) ||
            (cls != null && cls.contains("WebView", ignoreCase = true))
        if (isWebContext) {
            if (candidate != null) {
                findFocusedEditableDescendant(candidate)?.let { return it }
            }
            val root = runCatching { rootInActiveWindow }.getOrNull()
            if (root != null) {
                findFocusedEditableDescendant(root)?.let { return it }
            }
        }
        return null
    }

    private fun buildFieldKey(node: AccessibilityNodeInfo, pkg: String?): String {
        val resName = node.viewIdResourceName.orEmpty()
        val cls = node.className?.toString().orEmpty()
        val hint = node.hintText?.toString().orEmpty()
        return "${pkg.orEmpty()}|${node.windowId}|$resName|$cls|$hint"
    }

    /**
     * Injects dictated text into the currently focused editable field. Must run on Main thread
     * so ClipboardManager always has a Looper:
     * - Browsers/WebViews (except native address/search bars): Clipboard + ACTION_PASTE first,
     *   then ACTION_SET_TEXT fallback.
     * - Native EditTexts: ACTION_SET_TEXT cursor-aware splice first, then paste fallback.
     * - Both failed: leave text on clipboard and show toast.
     */
    suspend fun injectText(dictatedText: String, settings: AppSettings): InsertionOutcome {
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

        val preferPaste = InsertionStrategy.shouldPreferPaste(
            packageName = target.packageName?.toString(),
            className = target.className?.toString(),
            viewIdResourceName = target.viewIdResourceName,
        )

        val pasteText = if (preferPaste && selStart < 0 && selEnd < 0) {
            TextFormatting.formatForStandaloneInsert(dictatedText, settings.trailingSpace)
        } else if (splice.insertedText.isNotEmpty()) {
            splice.insertedText
        } else {
            TextFormatting.formatForStandaloneInsert(dictatedText, settings.trailingSpace)
        }

        if (preferPaste) {
            if (tryPaste(target, pasteText, settings)) {
                return InsertionOutcome(
                    inserted = true,
                    previousText = existingText,
                    insertedText = pasteText,
                )
            }
            if (trySetText(target, splice)) {
                return InsertionOutcome(
                    inserted = true,
                    previousText = existingText,
                    insertedText = splice.insertedText,
                )
            }
        } else {
            if (trySetText(target, splice)) {
                return InsertionOutcome(
                    inserted = true,
                    previousText = existingText,
                    insertedText = splice.insertedText,
                )
            }
            if (tryPaste(target, pasteText, settings)) {
                return InsertionOutcome(
                    inserted = true,
                    previousText = existingText,
                    insertedText = pasteText,
                )
            }
        }

        // Both paths failed — pasteText is already on clipboard from tryPaste.
        showCopiedToast()
        return InsertionOutcome(inserted = false, insertedText = pasteText)
    }

    private fun trySetText(target: AccessibilityNodeInfo, splice: CursorSpliceResult): Boolean {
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
        }
        return setOk
    }

    private suspend fun tryPaste(
        target: AccessibilityNodeInfo,
        pasteText: String,
        settings: AppSettings,
    ): Boolean {
        val clipboard = getSystemService(ClipboardManager::class.java)
        val previousClip: ClipData? = if (settings.restoreClipboard) {
            runCatching { clipboard?.primaryClip }.getOrNull()
        } else {
            null
        }

        val transientClip = ClipData.newPlainText("TinyQuill", pasteText).apply {
            description.extras = PersistableBundle().apply {
                val key = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    ClipDescription.EXTRA_IS_SENSITIVE
                } else {
                    ClipboardPrivacyPolicy.EXTRA_IS_SENSITIVE_KEY
                }
                putBoolean(key, true)
            }
        }
        clipboard?.setPrimaryClip(transientClip)
        delay(CLIPBOARD_SETTLE_DELAY_MS)
        runCatching { target.refresh() }
        val pasteOk = runCatching {
            target.performAction(AccessibilityNodeInfo.ACTION_PASTE)
        }.getOrDefault(false)

        if (pasteOk) {
            when (
                ClipboardPrivacyPolicy.decidePostPasteAction(
                    restoreClipboard = settings.restoreClipboard,
                    hadPreviousClip = previousClip != null,
                )
            ) {
                PostPasteClipboardAction.RESTORE_PREVIOUS -> {
                    mainHandler.postDelayed(
                        {
                            runCatching { clipboard?.setPrimaryClip(previousClip!!) }
                        },
                        CLIPBOARD_RESTORE_DELAY_MS,
                    )
                }
                PostPasteClipboardAction.CLEAR_EMPTY -> {
                    mainHandler.postDelayed(
                        {
                            runCatching { clipboard?.clearPrimaryClip() }
                        },
                        CLIPBOARD_RESTORE_DELAY_MS,
                    )
                }
                PostPasteClipboardAction.KEEP_PASTED -> Unit
            }
        }
        return pasteOk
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
        val rootFocused = runCatching {
            rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
        }.getOrNull()
        if (rootFocused != null) return rootFocused
        val windowList = runCatching { windows }.getOrNull() ?: return null
        for (win in windowList) {
            if (win.type == AccessibilityWindowInfo.TYPE_APPLICATION && win.isFocused) {
                val winFocus = runCatching {
                    win.root?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
                }.getOrNull()
                if (winFocus != null) return winFocus
            }
        }
        return null
    }

    private fun resolveEditableTarget(): AccessibilityNodeInfo? {
        val live = resolveEditableNode(findFocusedInputNode(), currentPackageName)
        if (live != null) {
            replaceLastEditableNode(live)
            return live
        }
        val cached = lastEditableNode
        if (cached != null && runCatching { cached.refresh() }.getOrDefault(false) && isEditableNode(cached)) {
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
        private const val CLIPBOARD_SETTLE_DELAY_MS = 45L
        private const val CLIPBOARD_RESTORE_DELAY_MS = 500L
        private const val FOCUS_REPROBE_DELAY_MS = 150L
        private const val MAX_DESCENDANT_VISITS = 60
        private const val MAX_DESCENDANT_DEPTH = 6
        private const val NON_FIELD_DISMISS_KEY = "__non_field_edge_tab__"

        @Volatile
        var activeInstance: TinyQuillAccessibilityService? = null
            private set
    }
}
