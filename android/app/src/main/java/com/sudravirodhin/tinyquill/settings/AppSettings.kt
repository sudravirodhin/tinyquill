package com.sudravirodhin.tinyquill.settings

import android.content.Context
import android.content.SharedPreferences
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import com.sudravirodhin.tinyquill.overlay.DockSide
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
    val overlayDockSide: String = DockSide.RIGHT.prefValue,
    val overlaySavedY: Int = -1,
    val linkedDictionaryUri: String? = null,
    val linkedDictionaryDisplayName: String? = null,
    val linkedDictionaryLastModified: Long = 0L,
) {
    val dockSide: DockSide
        get() = DockSide.fromPref(overlayDockSide)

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

data class SafSyncResult(
    val reloaded: Boolean,
    val displayName: String? = null,
    val error: String? = null,
)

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
            overlayDockSide = prefs.getString(KEY_OVERLAY_DOCK_SIDE, DockSide.RIGHT.prefValue)
                ?: DockSide.RIGHT.prefValue,
            overlaySavedY = prefs.getInt(KEY_OVERLAY_SAVED_Y, -1),
            linkedDictionaryUri = prefs.getString(KEY_LINKED_DICT_URI, null),
            linkedDictionaryDisplayName = prefs.getString(KEY_LINKED_DICT_NAME, null),
            linkedDictionaryLastModified = prefs.getLong(KEY_LINKED_DICT_MTIME, 0L),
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
            .putString(KEY_OVERLAY_DOCK_SIDE, updated.overlayDockSide)
            .putInt(KEY_OVERLAY_SAVED_Y, updated.overlaySavedY)
            .putString(KEY_LINKED_DICT_URI, updated.linkedDictionaryUri)
            .putString(KEY_LINKED_DICT_NAME, updated.linkedDictionaryDisplayName)
            .putLong(KEY_LINKED_DICT_MTIME, updated.linkedDictionaryLastModified)
            .apply()
        _settings.value = updated
    }

    fun updateOverlayPosition(dockSide: DockSide, savedY: Int) {
        update {
            it.copy(
                overlayDockSide = dockSide.prefValue,
                overlaySavedY = savedY,
            )
        }
    }

    fun resetOverlayPosition() {
        update {
            it.copy(
                overlayDockSide = DockSide.RIGHT.prefValue,
                overlaySavedY = -1,
            )
        }
    }

    fun readDictionaryText(): String {
        val file = dictionaryFile
        return if (file.isFile) file.readText(Charsets.UTF_8) else ""
    }

    /**
     * Atomically saves [text] to local `dictionary.txt` and, when a linked SAF file is configured,
     * mirrors the updated content back to that SAF document (Syncthing/Drive sync).
     */
    fun writeDictionaryText(text: String, syncToLinkedSaf: Boolean = true): Boolean {
        val normalized = if (text.isNotEmpty() && !text.endsWith("\n")) "$text\n" else text
        val target = dictionaryFile
        val tmp = File(target.parentFile, "${target.name}.tmp")
        tmp.writeText(normalized, Charsets.UTF_8)
        if (!tmp.renameTo(target)) {
            target.writeText(normalized, Charsets.UTF_8)
            tmp.delete()
        }

        if (!syncToLinkedSaf) return true
        val uriStr = _settings.value.linkedDictionaryUri ?: return true
        return writeTextToSafUri(Uri.parse(uriStr), normalized)
    }

    fun appendDictionaryLines(lines: List<String>, syncToLinkedSaf: Boolean = true): Int {
        val existing = readDictionaryText()
        val existingNormalized = existing.lines().map { it.trim() }.filter { it.isNotEmpty() }.toMutableSet()
        val toAdd = mutableListOf<String>()
        for (raw in lines) {
            val clean = raw.trim()
            if (clean.isEmpty()) continue
            if (existingNormalized.none { it.equals(clean, ignoreCase = true) }) {
                existingNormalized.add(clean)
                toAdd.add(clean)
            }
        }
        if (toAdd.isEmpty()) return 0

        val builder = StringBuilder(existing)
        if (builder.isNotEmpty() && !builder.endsWith("\n")) {
            builder.append('\n')
        }
        for (line in toAdd) {
            builder.append(line).append('\n')
        }
        writeDictionaryText(builder.toString(), syncToLinkedSaf = syncToLinkedSaf)
        return toAdd.size
    }

    fun appendIgnoreRule(heard: String) {
        val clean = heard.trim()
        if (clean.isEmpty()) return
        appendDictionaryLines(listOf("!ignore $clean"), syncToLinkedSaf = true)
    }

    fun linkSafDictionary(uri: Uri): SafSyncResult {
        val meta = querySafMetadata(uri)
        val content = readTextFromSafUri(uri)
            ?: return SafSyncResult(reloaded = false, error = "Unable to read selected file")
        writeDictionaryText(content, syncToLinkedSaf = false)
        update {
            it.copy(
                linkedDictionaryUri = uri.toString(),
                linkedDictionaryDisplayName = meta.first ?: uri.lastPathSegment ?: "dictionary.txt",
                linkedDictionaryLastModified = meta.second,
            )
        }
        return SafSyncResult(reloaded = true, displayName = meta.first)
    }

    fun unlinkSafDictionary() {
        update {
            it.copy(
                linkedDictionaryUri = null,
                linkedDictionaryDisplayName = null,
                linkedDictionaryLastModified = 0L,
            )
        }
    }

    /**
     * Checks the linked SAF document's last-modified timestamp (and display name).
     * If newer than the last synced mtime (or if [force] is true), reloads it into local `dictionary.txt`.
     */
    fun syncFromLinkedSafIfNewer(force: Boolean = false): SafSyncResult {
        val current = _settings.value
        val uriStr = current.linkedDictionaryUri ?: return SafSyncResult(reloaded = false)
        val uri = Uri.parse(uriStr)
        val (displayName, mtime) = querySafMetadata(uri)

        val shouldReload = force || mtime == 0L || mtime != current.linkedDictionaryLastModified ||
            (displayName != null && displayName != current.linkedDictionaryDisplayName)
        if (!shouldReload) {
            return SafSyncResult(reloaded = false, displayName = displayName)
        }

        val remoteText = readTextFromSafUri(uri)
            ?: return SafSyncResult(
                reloaded = false,
                displayName = displayName,
                error = "Linked file unavailable",
            )

        val localText = readDictionaryText()
        if (remoteText != localText) {
            writeDictionaryText(remoteText, syncToLinkedSaf = false)
        }
        update {
            it.copy(
                linkedDictionaryDisplayName = displayName ?: it.linkedDictionaryDisplayName,
                linkedDictionaryLastModified = mtime,
            )
        }
        return SafSyncResult(reloaded = remoteText != localText, displayName = displayName)
    }

    fun readTextFromSafUri(uri: Uri): String? = runCatching {
        context.contentResolver.openInputStream(uri)?.use { stream ->
            stream.bufferedReader(Charsets.UTF_8).readText()
        }
    }.getOrNull()

    fun writeTextToSafUri(uri: Uri, text: String): Boolean = runCatching {
        context.contentResolver.openOutputStream(uri, "wt")?.use { stream ->
            stream.write(text.toByteArray(Charsets.UTF_8))
            stream.flush()
        } ?: return false
        val (_, newMtime) = querySafMetadata(uri)
        if (newMtime > 0L && _settings.value.linkedDictionaryUri == uri.toString()) {
            update { it.copy(linkedDictionaryLastModified = newMtime) }
        }
        true
    }.getOrDefault(false)

    private fun querySafMetadata(uri: Uri): Pair<String?, Long> {
        var displayName: String? = null
        var lastModified = 0L
        runCatching {
            val projection = arrayOf(
                OpenableColumns.DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_LAST_MODIFIED,
            )
            context.contentResolver.query(uri, projection, null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameIdx >= 0 && !cursor.isNull(nameIdx)) {
                        displayName = cursor.getString(nameIdx)
                    }
                    val modIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED)
                    if (modIdx >= 0 && !cursor.isNull(modIdx)) {
                        lastModified = cursor.getLong(modIdx)
                    }
                }
            }
        }
        return displayName to lastModified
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
        private const val KEY_OVERLAY_DOCK_SIDE = "overlay_dock_side"
        private const val KEY_OVERLAY_SAVED_Y = "overlay_saved_y"
        private const val KEY_LINKED_DICT_URI = "linked_dict_uri"
        private const val KEY_LINKED_DICT_NAME = "linked_dict_name"
        private const val KEY_LINKED_DICT_MTIME = "linked_dict_mtime"
    }
}
