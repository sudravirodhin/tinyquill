package com.sudravirodhin.tinyquill.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Badge
import androidx.compose.material3.Button
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.sudravirodhin.tinyquill.engine.DictationController
import com.sudravirodhin.tinyquill.nativebridge.DictionaryStatsDto
import com.sudravirodhin.tinyquill.nativebridge.SuggestionDto
import com.sudravirodhin.tinyquill.settings.SettingsStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun DictionaryScreen(
    settingsStore: SettingsStore,
    dictationController: DictationController,
    externalRefreshToken: Int,
    onLinkSafFile: () -> Unit,
    onImportOnce: () -> Unit,
    onExportOnce: () -> Unit,
    onStatusMessage: (String) -> Unit,
) {
    val settings by settingsStore.settings.collectAsState()
    val scope = rememberCoroutineScope()

    var dictText by remember { mutableStateOf("") }
    var savedText by remember { mutableStateOf("") }
    var stats by remember { mutableStateOf<DictionaryStatsDto?>(null) }
    var suggestions by remember { mutableStateOf<List<SuggestionDto>>(emptyList()) }
    var scanning by remember { mutableStateOf(false) }

    suspend fun reloadFromDisk() {
        val text = withContext(Dispatchers.IO) {
            settingsStore.syncFromLinkedSafIfNewer(force = false)
            settingsStore.readDictionaryText()
        }
        dictText = text
        savedText = text
        stats = runCatching { dictationController.validateDictionary(text) }.getOrNull()
    }

    LaunchedEffect(externalRefreshToken, settings.linkedDictionaryUri) {
        reloadFromDisk()
    }

    LaunchedEffect(dictText) {
        stats = runCatching { dictationController.validateDictionary(dictText) }.getOrNull()
    }

    val isDirty = dictText != savedText
    val hotwordCount = stats?.hotwordCount ?: 0
    val maxHotwords = stats?.maxHotwords ?: 64

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        // Header stats & SAF sync card
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "Personal Dictionary",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Badge(
                        containerColor = if (hotwordCount >= maxHotwords) {
                            MaterialTheme.colorScheme.errorContainer
                        } else {
                            MaterialTheme.colorScheme.primaryContainer
                        },
                        contentColor = if (hotwordCount >= maxHotwords) {
                            MaterialTheme.colorScheme.onErrorContainer
                        } else {
                            MaterialTheme.colorScheme.onPrimaryContainer
                        },
                    ) {
                        Text(
                            text = "$hotwordCount / $maxHotwords hotwords",
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                        )
                    }
                }

                stats?.let { s ->
                    Text(
                        text = "${s.canonicalCount} terms · ${s.explicitRuleCount} rules · ${s.ignoredCount} ignores",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                HorizontalDivider()

                val linkedName = settings.linkedDictionaryDisplayName
                if (settings.linkedDictionaryUri != null) {
                    Text(
                        text = "Linked file (auto-reloads on mtime change): ${linkedName ?: "dictionary.txt"}",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        FilledTonalButton(
                            onClick = {
                                scope.launch {
                                    val res = withContext(Dispatchers.IO) {
                                        settingsStore.syncFromLinkedSafIfNewer(force = true)
                                    }
                                    reloadFromDisk()
                                    onStatusMessage(
                                        res.error ?: if (res.reloaded) "Reloaded linked dictionary" else "Already up to date",
                                    )
                                }
                            },
                        ) {
                            Text("Reload Now")
                        }
                        OutlinedButton(
                            onClick = {
                                settingsStore.unlinkSafDictionary()
                                onStatusMessage("Unlinked external dictionary file")
                            },
                        ) {
                            Text("Unlink")
                        }
                    }
                } else {
                    Text(
                        text = "Link a shared dictionary.txt (e.g. Syncthing or Drive) for automatic live reload, or import/export once.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    FilledTonalButton(onClick = onLinkSafFile) {
                        Text(if (settings.linkedDictionaryUri != null) "Change Linked File" else "Link File (SAF)")
                    }
                    OutlinedButton(onClick = onImportOnce) {
                        Text("Import")
                    }
                    OutlinedButton(onClick = onExportOnce) {
                        Text("Export")
                    }
                }
            }
        }

        // Editor card
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = "dictionary.txt",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "One term per line. Use `heard => Canonical` for explicit fixes and `!ignore phrase` to block an auto-fix.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = dictText,
                    onValueChange = { dictText = it },
                    modifier = Modifier.fillMaxWidth(),
                    minLines = 8,
                    maxLines = 16,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    placeholder = {
                        Text(
                            "# Example\nTinyQuill\ntiny quill => TinyQuill\n!ignore quill",
                            fontFamily = FontFamily.Monospace,
                        )
                    },
                )
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Button(
                        enabled = isDirty,
                        onClick = {
                            scope.launch {
                                val ok = withContext(Dispatchers.IO) {
                                    settingsStore.writeDictionaryText(dictText, syncToLinkedSaf = true)
                                }
                                savedText = dictText
                                onStatusMessage(
                                    if (settings.linkedDictionaryUri != null && !ok) {
                                        "Saved locally (linked SAF file write failed)"
                                    } else {
                                        "Dictionary saved"
                                    },
                                )
                            }
                        },
                    ) {
                        Text("Save")
                    }
                    if (isDirty) {
                        TextButton(onClick = { dictText = savedText }) {
                            Text("Revert")
                        }
                    }
                }
            }
        }

        // Near-miss suggestions card
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "Near-Miss Suggestions",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    FilledTonalButton(
                        enabled = !scanning,
                        onClick = {
                            scope.launch {
                                scanning = true
                                val result = runCatching {
                                    dictationController.scanSuggestions(dictText)
                                }.getOrNull()
                                suggestions = result?.suggestions.orEmpty()
                                scanning = false
                                onStatusMessage(
                                    if (suggestions.isEmpty()) {
                                        "No new suggestions found in history"
                                    } else {
                                        "Found ${suggestions.size} suggestion(s)"
                                    },
                                )
                            }
                        },
                    ) {
                        Text(if (scanning) "Scanning…" else "Scan History")
                    }
                }

                if (suggestions.isEmpty()) {
                    Text(
                        text = "Scan your dictation history to find recurring near-misses for your dictionary terms.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    suggestions.forEach { item ->
                        HorizontalDivider()
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                                Text(
                                    text = "${item.heard} → ${item.suggested}",
                                    style = MaterialTheme.typography.bodyMedium,
                                    fontWeight = FontWeight.Medium,
                                )
                            }
                            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                AssistChip(
                                    onClick = {
                                        scope.launch {
                                            withContext(Dispatchers.IO) {
                                                settingsStore.appendDictionaryLines(
                                                    listOf("${item.heard} => ${item.suggested}"),
                                                    syncToLinkedSaf = true,
                                                )
                                            }
                                            suggestions = suggestions.filterNot { it == item }
                                            reloadFromDisk()
                                            onStatusMessage("Added rule: ${item.heard} => ${item.suggested}")
                                        }
                                    },
                                    label = { Text("Accept") },
                                )
                                AssistChip(
                                    onClick = {
                                        scope.launch {
                                            withContext(Dispatchers.IO) {
                                                settingsStore.appendIgnoreRule(item.heard)
                                            }
                                            suggestions = suggestions.filterNot { it == item }
                                            reloadFromDisk()
                                            onStatusMessage("Ignored: ${item.heard}")
                                        }
                                    },
                                    label = { Text("Ignore") },
                                )
                            }
                        }
                    }
                }
            }
        }

        Spacer(modifier = Modifier.height(16.dp))
    }
}
