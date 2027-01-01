package com.sudravirodhin.tinyquill.ui

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.sudravirodhin.tinyquill.engine.DictationController
import com.sudravirodhin.tinyquill.nativebridge.HistoryEntryDto
import kotlinx.coroutines.launch

@Composable
fun HistoryScreen(
    dictationController: DictationController,
    onNavigateToDictionary: () -> Unit,
    onStatusMessage: (String) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var entries by remember { mutableStateOf<List<HistoryEntryDto>>(emptyList()) }
    var searchQuery by remember { mutableStateOf("") }
    var showClearDialog by remember { mutableStateOf(false) }
    var scanning by remember { mutableStateOf(false) }

    suspend fun loadHistory() {
        entries = runCatching { dictationController.listHistory(limit = 500) }
            .getOrDefault(emptyList())
            .reversed()
    }

    LaunchedEffect(Unit) {
        loadHistory()
    }

    val filtered = remember(entries, searchQuery) {
        val q = searchQuery.trim()
        if (q.isEmpty()) entries else entries.filter { it.text.contains(q, ignoreCase = true) }
    }

    if (showClearDialog) {
        AlertDialog(
            onDismissRequest = { showClearDialog = false },
            title = { Text("Clear dictation history?") },
            text = { Text("This permanently deletes all saved entries from history.jsonl.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        showClearDialog = false
                        scope.launch {
                            dictationController.clearHistory()
                            loadHistory()
                            onStatusMessage("History cleared")
                        }
                    },
                ) {
                    Text("Clear")
                }
            },
            dismissButton = {
                TextButton(onClick = { showClearDialog = false }) {
                    Text("Cancel")
                }
            },
        )
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        OutlinedTextField(
            value = searchQuery,
            onValueChange = { searchQuery = it },
            modifier = Modifier.fillMaxWidth(),
            singleLine = true,
            label = { Text("Search transcripts") },
            placeholder = { Text("Filter history…") },
        )

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            FilledTonalButton(
                enabled = !scanning && entries.isNotEmpty(),
                onClick = {
                    scope.launch {
                        scanning = true
                        val scan = runCatching { dictationController.scanSuggestions() }.getOrNull()
                        scanning = false
                        val count = scan?.suggestions?.size ?: 0
                        if (count > 0) {
                            onStatusMessage("Found $count near-miss suggestion(s) — open Dictionary to review")
                            onNavigateToDictionary()
                        } else {
                            onStatusMessage("No new near-miss suggestions found")
                        }
                    }
                },
            ) {
                Text(if (scanning) "Scanning…" else "Scan Suggestions")
            }

            OutlinedButton(
                onClick = { scope.launch { loadHistory() } },
            ) {
                Text("Refresh")
            }

            if (entries.isNotEmpty()) {
                TextButton(onClick = { showClearDialog = true }) {
                    Text("Clear")
                }
            }
        }

        if (filtered.isEmpty()) {
            ElevatedCard(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp)) {
                    Text(
                        text = if (entries.isEmpty()) {
                            "No dictations yet. Your offline transcripts will appear here."
                        } else {
                            "No transcripts match \"$searchQuery\"."
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        } else {
            LazyColumn(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                items(filtered, key = { "${it.timestamp}-${it.text.hashCode()}" }) { entry ->
                    ElevatedCard(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier.padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = "${entry.timestamp.take(19).replace('T', ' ')} · ${formatDuration(entry.durationMs)}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                TextButton(
                                    onClick = {
                                        val clipboard = context.getSystemService(ClipboardManager::class.java)
                                        clipboard?.setPrimaryClip(ClipData.newPlainText("TinyQuill", entry.text))
                                        onStatusMessage("Copied transcript")
                                    },
                                ) {
                                    Text("Copy")
                                }
                            }
                            Text(
                                text = entry.text,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Normal,
                            )
                        }
                    }
                }
                item {
                    Spacer(modifier = Modifier.height(12.dp))
                }
            }
        }
    }
}

internal fun formatDuration(durationMs: Long): String {
    if (durationMs <= 0L) return "<1s"
    val tenths = (durationMs / 100L).coerceAtLeast(1L)
    return if (tenths < 100L) {
        "${tenths / 10}.${tenths % 10}s"
    } else {
        "${durationMs / 1000L}s"
    }
}
