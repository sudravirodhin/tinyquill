package com.sudravirodhin.tinyquill.settings

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.io.File

data class AppSettings(
    val alwaysShowEdgeTab: Boolean = false,
    val holdToTalk: Boolean = false,
    val trailingEllipsis: String = "period",
    val autoLeadingSpace: Boolean = true,
    val trailingSpace: Boolean = false,
    val restoreClipboard: Boolean = true,
    val hapticsEnabled: Boolean = true,
    val earconsEnabled: Boolean = false,
    val hotwordScore: Float = 1.5f,
    val excludedPackages: Set<String> = DEFAULT_EXCLUDED_PACKAGES,
) {
    companion object {
        val DEFAULT_EXCLUDED_PACKAGES: Set<String> = setOf(
            // Password managers & authenticators
            "com.google.android.apps.authenticator2",
            "com.authy.authy",
            "com.agilebits.onepassword",
            "com.onepassword.android",
            "com.x8bit.bitwarden",
            "com.kunzisoft.keepass.free",
            "com.kunzisoft.keepass.pro",
            "keepass2android.keepass2android",
            "com.duosecurity.duomobile",
            "com.azure.authenticator",
            "com.yubico.yubioath",
            "com.beemdevelopment.aegis",
            "org.liberty.android.freeotpplus",
            // Banking & finance
            "com.chase.sig.android",
            "com.infonow.bofa",
            "com.wf.wellsfargomobile",
            "com.konylabs.capitalone",
            "com.usaa.mobile.android.usaa",
            "com.citi.citimobile",
            "com.schwab.mobile",
            "com.fidelity.android",
            "com.venmo",
            "com.squareup.cash",
            "com.paypal.android.p2pmobile",
            "com.coinbase.android",
        )
    }
}

class SettingsStore(private val context: Context) {
    private val prefs: SharedPreferences =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private val _settings = MutableStateFlow(loadFromPrefs())
    val settings: StateFlow<AppSettings> = _settings.asStateFlow()

    val dictionaryFile: File
        get() = File(context.filesDir, "dictionary.txt")

    val historyFile: File
        get() = File(context.filesDir, "history.jsonl")

    private fun loadFromPrefs(): AppSettings {
        val storedExcluded = prefs.getStringSet(KEY_EXCLUDED_PACKAGES, null)
        return AppSettings(
            alwaysShowEdgeTab = prefs.getBoolean(KEY_ALWAYS_SHOW_EDGE_TAB, false),
            holdToTalk = prefs.getBoolean(KEY_HOLD_TO_TALK, false),
            trailingEllipsis = prefs.getString(KEY_TRAILING_ELLIPSIS, "period") ?: "period",
            autoLeadingSpace = prefs.getBoolean(KEY_AUTO_LEADING_SPACE, true),
            trailingSpace = prefs.getBoolean(KEY_TRAILING_SPACE, false),
            restoreClipboard = prefs.getBoolean(KEY_RESTORE_CLIPBOARD, true),
            hapticsEnabled = prefs.getBoolean(KEY_HAPTICS_ENABLED, true),
            earconsEnabled = prefs.getBoolean(KEY_EARCONS_ENABLED, false),
            hotwordScore = prefs.getFloat(KEY_HOTWORD_SCORE, 1.5f),
            excludedPackages = storedExcluded?.toSet() ?: AppSettings.DEFAULT_EXCLUDED_PACKAGES,
        )
    }

    fun update(transform: (AppSettings) -> AppSettings) {
        val updated = transform(_settings.value)
        prefs.edit()
            .putBoolean(KEY_ALWAYS_SHOW_EDGE_TAB, updated.alwaysShowEdgeTab)
            .putBoolean(KEY_HOLD_TO_TALK, updated.holdToTalk)
            .putString(KEY_TRAILING_ELLIPSIS, updated.trailingEllipsis)
            .putBoolean(KEY_AUTO_LEADING_SPACE, updated.autoLeadingSpace)
            .putBoolean(KEY_TRAILING_SPACE, updated.trailingSpace)
            .putBoolean(KEY_RESTORE_CLIPBOARD, updated.restoreClipboard)
            .putBoolean(KEY_HAPTICS_ENABLED, updated.hapticsEnabled)
            .putBoolean(KEY_EARCONS_ENABLED, updated.earconsEnabled)
            .putFloat(KEY_HOTWORD_SCORE, updated.hotwordScore)
            .putStringSet(KEY_EXCLUDED_PACKAGES, updated.excludedPackages)
            .apply()
        _settings.value = updated
    }

    fun readDictionaryText(): String {
        val file = dictionaryFile
        return if (file.isFile) file.readText(Charsets.UTF_8) else ""
    }

    fun appendIgnoreRule(heard: String) {
        val clean = heard.trim()
        if (clean.isEmpty()) return
        val existing = readDictionaryText()
        val line = "!ignore $clean"
        val existingLines = existing.lines().map { it.trim() }
        if (existingLines.any { it.equals(line, ignoreCase = true) }) return

        val builder = StringBuilder(existing)
        if (builder.isNotEmpty() && !builder.endsWith("\n")) {
            builder.append('\n')
        }
        builder.append(line).append('\n')
        dictionaryFile.writeText(builder.toString(), Charsets.UTF_8)
    }

    companion object {
        private const val PREFS_NAME = "tinyquill_settings"
        private const val KEY_ALWAYS_SHOW_EDGE_TAB = "always_show_edge_tab"
        private const val KEY_HOLD_TO_TALK = "hold_to_talk"
        private const val KEY_TRAILING_ELLIPSIS = "trailing_ellipsis"
        private const val KEY_AUTO_LEADING_SPACE = "auto_leading_space"
        private const val KEY_TRAILING_SPACE = "trailing_space"
        private const val KEY_RESTORE_CLIPBOARD = "restore_clipboard"
        private const val KEY_HAPTICS_ENABLED = "haptics_enabled"
        private const val KEY_EARCONS_ENABLED = "earcons_enabled"
        private const val KEY_HOTWORD_SCORE = "hotword_score"
        private const val KEY_EXCLUDED_PACKAGES = "excluded_packages"
    }
}
