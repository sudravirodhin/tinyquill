package com.sudravirodhin.tinyquill.text

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class InsertionStrategyTest {
    @Test
    fun chromeWebInputsPreferPaste() {
        assertTrue(
            InsertionStrategy.shouldPreferPaste(
                packageName = "com.android.chrome",
                className = "android.widget.EditText",
                viewIdResourceName = null,
            ),
        )
        assertTrue(
            InsertionStrategy.shouldPreferPaste(
                packageName = "com.android.chrome",
                className = "android.view.View",
                viewIdResourceName = "prompt-textarea",
            ),
        )
    }

    @Test
    fun chromeNativeBarsUseSetText() {
        assertFalse(
            InsertionStrategy.shouldPreferPaste(
                packageName = "com.android.chrome",
                className = "android.widget.EditText",
                viewIdResourceName = "com.android.chrome:id/url_bar",
            ),
        )
        assertFalse(
            InsertionStrategy.shouldPreferPaste(
                packageName = "com.android.chrome",
                className = "android.widget.EditText",
                viewIdResourceName = "com.android.chrome:id/search_box_text",
            ),
        )
    }

    @Test
    fun otherMajorBrowsersPreferPaste() {
        val browsers = listOf(
            "org.mozilla.firefox",
            "com.brave.browser",
            "com.microsoft.emmx",
            "com.sec.android.app.sbrowser",
        )
        for (pkg in browsers) {
            assertTrue(
                "Expected paste preference for $pkg",
                InsertionStrategy.shouldPreferPaste(
                    packageName = pkg,
                    className = "android.widget.EditText",
                    viewIdResourceName = null,
                ),
            )
        }
    }

    @Test
    fun nativeAndroidAppsUseSetText() {
        assertFalse(
            InsertionStrategy.shouldPreferPaste(
                packageName = "com.google.android.apps.messaging",
                className = "android.widget.EditText",
                viewIdResourceName = "com.google.android.apps.messaging:id/compose_message_text",
            ),
        )
        assertFalse(
            InsertionStrategy.shouldPreferPaste(
                packageName = "com.google.android.keep",
                className = "android.widget.EditText",
                viewIdResourceName = null,
            ),
        )
    }

    @Test
    fun embeddedWebViewsPreferPaste() {
        assertTrue(
            InsertionStrategy.shouldPreferPaste(
                packageName = "com.example.someapp",
                className = "android.webkit.WebView",
                viewIdResourceName = null,
            ),
        )
        assertTrue(
            InsertionStrategy.shouldPreferPaste(
                packageName = "com.example.someapp",
                className = "android.view.View",
                viewIdResourceName = null,
            ),
        )
    }
}
