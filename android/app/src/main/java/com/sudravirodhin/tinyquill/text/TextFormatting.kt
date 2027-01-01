package com.sudravirodhin.tinyquill.text

import android.text.InputType

data class CursorSpliceResult(
    val newText: String,
    val insertedText: String,
    val newCursorPos: Int,
)

object TextFormatting {
    private val NO_LEADING_SPACE_PREFIXES = setOf('.', ',', '!', '?', ';', ':', ')', ']', '}')
    private val NO_SPACE_AFTER_CHARS = setOf(' ', '\t', '\n', '\r', '(', '[', '{', '/', '-', '—', '"', '\'')

    /**
     * Formats dictated text for insertion at [selStart..selEnd] inside [existingText],
     * adding a leading space when appropriate and optional trailing space.
     */
    fun spliceAtCursor(
        existingText: String,
        selStart: Int,
        selEnd: Int,
        dictatedText: String,
        autoLeadingSpace: Boolean,
        trailingSpace: Boolean,
    ): CursorSpliceResult {
        val clean = dictatedText.trim()
        val length = existingText.length
        val start = if (selStart < 0 || selStart > length) length else selStart
        val end = if (selEnd < 0 || selEnd > length) start else maxOf(start, selEnd)

        if (clean.isEmpty()) {
            return CursorSpliceResult(
                newText = existingText,
                insertedText = "",
                newCursorPos = end,
            )
        }

        val before = existingText.substring(0, start)
        val after = existingText.substring(end)

        val needsLeadingSpace = autoLeadingSpace &&
            before.isNotEmpty() &&
            before.last() !in NO_SPACE_AFTER_CHARS &&
            clean.first() !in NO_LEADING_SPACE_PREFIXES

        val needsTrailingSpace = trailingSpace &&
            (after.isEmpty() || !after.first().isWhitespace())

        val inserted = buildString {
            if (needsLeadingSpace) append(' ')
            append(clean)
            if (needsTrailingSpace) append(' ')
        }

        val newText = before + inserted + after
        val newCursorPos = before.length + inserted.length
        return CursorSpliceResult(
            newText = newText,
            insertedText = inserted,
            newCursorPos = newCursorPos,
        )
    }

    /**
     * Formats dictated text for clipboard-paste fallback when existing text context is unknown.
     */
    fun formatForStandaloneInsert(
        dictatedText: String,
        trailingSpace: Boolean,
    ): String {
        val clean = dictatedText.trim()
        if (clean.isEmpty()) return ""
        return if (trailingSpace) "$clean " else clean
    }

    /**
     * Extracts the trailing portion of a live streaming preview so the compact pill
     * always shows the most recent words ("… most recent words").
     */
    fun formatTrailingPreview(rawPreview: String, maxChars: Int = 42): String {
        val normalized = rawPreview.trim().replace(Regex("\\s+"), " ")
        if (normalized.length <= maxChars) return normalized
        val sliceStart = normalized.length - (maxChars - 2)
        val spaceIdx = normalized.indexOf(' ', sliceStart)
        val tail = if (spaceIdx != -1 && spaceIdx < normalized.length - 4) {
            normalized.substring(spaceIdx + 1)
        } else {
            normalized.substring(sliceStart)
        }
        return "… $tail"
    }
}

object SensitiveFieldDetector {
    /**
     * Returns true if the focused field should suppress the floating dictation pill
     * (passwords, PINs, OTPs, numeric-only inputs, or apps in the user's exclusion list).
     */
    fun isSensitive(
        isPassword: Boolean,
        inputType: Int,
        packageName: String?,
        excludedPackages: Set<String>,
        hintText: CharSequence? = null,
    ): Boolean {
        if (isPassword) return true
        if (!packageName.isNullOrBlank() && packageName in excludedPackages) return true

        val typeClass = inputType and InputType.TYPE_MASK_CLASS
        val variation = inputType and InputType.TYPE_MASK_VARIATION

        when (typeClass) {
            InputType.TYPE_CLASS_TEXT -> {
                if (variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
                    variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD ||
                    variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
                ) {
                    return true
                }
            }
            InputType.TYPE_CLASS_NUMBER -> {
                // Hide on numeric-only fields (PIN, OTP, CVV, numeric password, account numbers).
                return true
            }
            InputType.TYPE_CLASS_PHONE -> {
                return true
            }
        }

        if (!hintText.isNullOrBlank()) {
            val lower = hintText.toString().lowercase()
            if (lower.contains("password") ||
                lower.contains("passcode") ||
                lower.contains("one-time") ||
                lower.contains("verification code") ||
                lower.contains("2fa") ||
                lower.contains("otp") ||
                lower == "pin" ||
                lower.endsWith(" pin") ||
                lower.startsWith("pin ")
            ) {
                return true
            }
        }

        return false
    }
}

object InsertionStrategy {
    private val BROWSER_PACKAGES = setOf(
        "com.android.chrome",
        "com.chrome.beta",
        "com.chrome.dev",
        "com.chrome.canary",
        "org.chromium.webview_shell",
        "com.brave.browser",
        "com.microsoft.emmx",
        "org.mozilla.firefox",
        "org.mozilla.firefox_beta",
        "com.sec.android.app.sbrowser",
        "com.opera.browser",
        "com.vivaldi.browser",
        "com.duckduckgo.mobile.android",
        "com.kiwibrowser.browser",
    )

    private val BROWSER_NATIVE_BAR_IDS = setOf(
        "url_bar",
        "search_box_text",
        "find_query",
        "toolbar_edit_url",
        "mozac_browser_toolbar_edit_url_view",
    )

    fun isBrowserPackage(packageName: String?): Boolean {
        val pkg = packageName?.lowercase() ?: return false
        return pkg in BROWSER_PACKAGES
    }

    /**
     * Returns true when clipboard + ACTION_PASTE should be tried before ACTION_SET_TEXT.
     * Web DOM inputs and contenteditable editors (React/Lexical/ProseMirror) inside browsers
     * and WebViews require real paste events, whereas native browser address bars and native
     * Android EditTexts work cleanly with zero-clipboard ACTION_SET_TEXT.
     */
    fun shouldPreferPaste(
        packageName: String?,
        className: String?,
        viewIdResourceName: String?,
    ): Boolean {
        val resId = viewIdResourceName?.lowercase()
        if (!resId.isNullOrBlank()) {
            val isNativeBar = BROWSER_NATIVE_BAR_IDS.any { bar ->
                resId == bar || resId.endsWith(":id/$bar")
            }
            if (isNativeBar) return false
        }

        if (isBrowserPackage(packageName)) return true

        val cls = className.orEmpty()
        if (cls.contains("WebView", ignoreCase = true)) return true
        if (cls == "android.view.View" && resId.isNullOrBlank()) return true

        return false
    }
}

enum class PostPasteClipboardAction {
    RESTORE_PREVIOUS,
    CLEAR_EMPTY,
    KEEP_PASTED,
}

object ClipboardPrivacyPolicy {
    const val EXTRA_IS_SENSITIVE_KEY = "android.content.extra.IS_SENSITIVE"

    fun decidePostPasteAction(
        restoreClipboard: Boolean,
        hadPreviousClip: Boolean,
    ): PostPasteClipboardAction = when {
        !restoreClipboard -> PostPasteClipboardAction.KEEP_PASTED
        hadPreviousClip -> PostPasteClipboardAction.RESTORE_PREVIOUS
        else -> PostPasteClipboardAction.CLEAR_EMPTY
    }
}
