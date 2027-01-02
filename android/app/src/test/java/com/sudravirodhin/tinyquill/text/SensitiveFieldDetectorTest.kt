package com.sudravirodhin.tinyquill.text

import android.text.InputType
import com.sudravirodhin.tinyquill.settings.AppSettings
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SensitiveFieldDetectorTest {
    private val defaults = AppSettings.DEFAULT_EXCLUDED_PACKAGES

    @Test
    fun detectsPasswordFlag() {
        assertTrue(
            SensitiveFieldDetector.isSensitive(
                isPassword = true,
                inputType = InputType.TYPE_CLASS_TEXT,
                packageName = "com.example.chat",
                excludedPackages = defaults,
            ),
        )
    }

    @Test
    fun detectsPasswordInputTypes() {
        val types = listOf(
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD,
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD,
            InputType.TYPE_CLASS_NUMBER,
            InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD,
            InputType.TYPE_CLASS_PHONE,
        )
        for (inputType in types) {
            assertTrue(
                "Expected inputType=$inputType to be sensitive",
                SensitiveFieldDetector.isSensitive(
                    isPassword = false,
                    inputType = inputType,
                    packageName = "com.example.notes",
                    excludedPackages = defaults,
                ),
            )
        }
    }

    @Test
    fun detectsDefaultExcludedBankingAndAuthenticatorPackages() {
        assertTrue(
            SensitiveFieldDetector.isSensitive(
                isPassword = false,
                inputType = InputType.TYPE_CLASS_TEXT,
                packageName = "com.x8bit.bitwarden",
                excludedPackages = defaults,
            ),
        )
        assertTrue(
            SensitiveFieldDetector.isSensitive(
                isPassword = false,
                inputType = InputType.TYPE_CLASS_TEXT,
                packageName = "com.chase.sig.android",
                excludedPackages = defaults,
            ),
        )
    }

    @Test
    fun detectsOtpAndPinHints() {
        assertTrue(
            SensitiveFieldDetector.isSensitive(
                isPassword = false,
                inputType = InputType.TYPE_CLASS_TEXT,
                packageName = "com.example.login",
                excludedPackages = defaults,
                hintText = "Enter 6-digit verification code",
            ),
        )
        assertTrue(
            SensitiveFieldDetector.isSensitive(
                isPassword = false,
                inputType = InputType.TYPE_CLASS_TEXT,
                packageName = "com.example.login",
                excludedPackages = defaults,
                hintText = "PIN",
            ),
        )
    }

    @Test
    fun allowsNormalMessagingAndNotesFields() {
        assertFalse(
            SensitiveFieldDetector.isSensitive(
                isPassword = false,
                inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE,
                packageName = "com.example.notes",
                excludedPackages = defaults,
                hintText = "Write a message",
            ),
        )
    }
}
