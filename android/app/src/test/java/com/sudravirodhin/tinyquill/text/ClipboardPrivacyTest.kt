package com.sudravirodhin.tinyquill.text

import org.junit.Assert.assertEquals
import org.junit.Test

class ClipboardPrivacyTest {
    @Test
    fun restoresPreviousClipWhenEnabledAndPresent() {
        assertEquals(
            PostPasteClipboardAction.RESTORE_PREVIOUS,
            ClipboardPrivacyPolicy.decidePostPasteAction(
                restoreClipboard = true,
                hadPreviousClip = true,
            ),
        )
    }

    @Test
    fun clearsClipboardWhenEnabledAndPreviouslyEmpty() {
        assertEquals(
            PostPasteClipboardAction.CLEAR_EMPTY,
            ClipboardPrivacyPolicy.decidePostPasteAction(
                restoreClipboard = true,
                hadPreviousClip = false,
            ),
        )
    }

    @Test
    fun keepsPastedClipWhenRestoreDisabled() {
        assertEquals(
            PostPasteClipboardAction.KEEP_PASTED,
            ClipboardPrivacyPolicy.decidePostPasteAction(
                restoreClipboard = false,
                hadPreviousClip = true,
            ),
        )
        assertEquals(
            PostPasteClipboardAction.KEEP_PASTED,
            ClipboardPrivacyPolicy.decidePostPasteAction(
                restoreClipboard = false,
                hadPreviousClip = false,
            ),
        )
    }
}
