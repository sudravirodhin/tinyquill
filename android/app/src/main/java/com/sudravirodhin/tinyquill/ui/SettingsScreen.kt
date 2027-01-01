package com.sudravirodhin.tinyquill.ui

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.speech.RecognizerIntent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.sudravirodhin.tinyquill.engine.DictationController
import com.sudravirodhin.tinyquill.models.ModelDownloadState
import com.sudravirodhin.tinyquill.models.ModelManager
import com.sudravirodhin.tinyquill.settings.AppSettings
import com.sudravirodhin.tinyquill.settings.SettingsStore

private data class InstalledAppItem(
    val label: String,
    val packageName: String,
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SettingsScreen(
    modelManager: ModelManager,
    settingsStore: SettingsStore,
    dictationController: DictationController,
    onStatusMessage: (String) -> Unit,
) {
    val settings by settingsStore.settings.collectAsState()
    val modelState by modelManager.state.collectAsState()
    val isModelLoaded by dictationController.isModelLoaded.collectAsState()
    val context = LocalContext.current

    val voiceSheetLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val first = result.data
                ?.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS)
                ?.firstOrNull()
            if (!first.isNullOrBlank()) {
                onStatusMessage("Voice sheet heard: \"$first\"")
            }
        }
    }

    var showExcludedAppsDialog by remember { mutableStateOf(false) }

    if (showExcludedAppsDialog) {
        ExcludedAppsDialog(
            excludedPackages = settings.excludedPackages,
            onTogglePackage = { pkg, excluded ->
                settingsStore.update { cur ->
                    val next = if (excluded) cur.excludedPackages + pkg else cur.excludedPackages - pkg
                    cur.copy(excludedPackages = next)
                }
            },
            onResetDefaults = {
                settingsStore.update { it.copy(excludedPackages = AppSettings.DEFAULT_EXCLUDED_PACKAGES) }
                onStatusMessage("Reset excluded apps to defaults")
            },
            onDismiss = { showExcludedAppsDialog = false },
        )
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        // Overlay & Gesture
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Overlay & Gesture",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                SettingsToggleRow(
                    title = "Always-visible edge tab",
                    subtitle = "Keep a 28×56dp side handle docked on screen outside text fields",
                    checked = settings.alwaysShowEdgeTab,
                    onCheckedChange = { v -> settingsStore.update { it.copy(alwaysShowEdgeTab = v) } },
                )
                SettingsToggleRow(
                    title = "Hold-to-talk gesture",
                    subtitle = "Press and hold the overlay button to dictate instead of tap-to-start/stop",
                    checked = settings.holdToTalk,
                    onCheckedChange = { v -> settingsStore.update { it.copy(holdToTalk = v) } },
                )
                HorizontalDivider()
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                        Text(
                            text = "Docked side: ${settings.overlayDockSide.replaceFirstChar { it.uppercase() }}",
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                        )
                        Text(
                            text = "Drag the idle button vertically or across edges; drop on bottom ✕ to hide for the current field.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    OutlinedButton(
                        onClick = {
                            settingsStore.resetOverlayPosition()
                            onStatusMessage("Reset overlay position to lower-right")
                        },
                    ) {
                        Text("Reset")
                    }
                }
            }
        }

        // System Voice Input
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "System Voice Input",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Registered as an offline RecognitionService and ACTION_RECOGNIZE_SPEECH handler for compatible third-party keyboards (HeliBoard, FlorisBoard) and voice-search apps.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                FilledTonalButton(
                    onClick = {
                        val intent = Intent(context, RecognizeSpeechActivity::class.java).putExtra(
                            RecognizerIntent.EXTRA_PROMPT,
                            "Test TinyQuill offline speech",
                        )
                        runCatching {
                            voiceSheetLauncher.launch(intent)
                        }.onFailure {
                            onStatusMessage("Could not launch Voice Sheet")
                        }
                    },
                ) {
                    Text("Test Voice Sheet")
                }
            }
        }

        // Text Formatting & Insertion
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Text Formatting & Insertion",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Trailing ellipsis handling",
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.Medium,
                )
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf("period" to "Period (.)", "keep" to "Keep (…)", "strip" to "Strip").forEach { (value, label) ->
                        FilterChip(
                            selected = settings.trailingEllipsis == value,
                            onClick = { settingsStore.update { it.copy(trailingEllipsis = value) } },
                            label = { Text(label) },
                        )
                    }
                }
                SettingsToggleRow(
                    title = "Smart leading space",
                    subtitle = "Insert a space automatically after existing non-whitespace text",
                    checked = settings.autoLeadingSpace,
                    onCheckedChange = { v -> settingsStore.update { it.copy(autoLeadingSpace = v) } },
                )
                SettingsToggleRow(
                    title = "Trailing space",
                    subtitle = "Append a space after each dictated phrase",
                    checked = settings.trailingSpace,
                    onCheckedChange = { v -> settingsStore.update { it.copy(trailingSpace = v) } },
                )
                SettingsToggleRow(
                    title = "Restore clipboard after paste fallback",
                    subtitle = "Marks browser clips sensitive, then restores previous clipboard (or clears if empty) after 500 ms",
                    checked = settings.restoreClipboard,
                    onCheckedChange = { v -> settingsStore.update { it.copy(restoreClipboard = v) } },
                )
            }
        }

        // Feedback
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Feedback",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                SettingsToggleRow(
                    title = "Haptic feedback",
                    subtitle = "Subtle vibration tick when starting and inserting",
                    checked = settings.hapticsEnabled,
                    onCheckedChange = { v -> settingsStore.update { it.copy(hapticsEnabled = v) } },
                )
                SettingsToggleRow(
                    title = "Audio earcons",
                    subtitle = "Play soft synthesized chimes on dictation start and stop",
                    checked = settings.earconsEnabled,
                    onCheckedChange = { v -> settingsStore.update { it.copy(earconsEnabled = v) } },
                )
                if (settings.earconsEnabled) {
                    TextButton(onClick = { dictationController.playTestEarcon() }) {
                        Text("Play Test Chime")
                    }
                }
            }
        }

        // Privacy & Excluded Apps
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Privacy & Excluded Apps",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "TinyQuill automatically hides on password, PIN, and OTP fields, plus ${settings.excludedPackages.size} excluded app(s).",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                FilledTonalButton(onClick = { showExcludedAppsDialog = true }) {
                    Text("Manage Excluded Apps (${settings.excludedPackages.size})")
                }
            }
        }

        // Speech Model & RAM
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = "Speech Model & RAM",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Hotword boost: %.1f".format(settings.hotwordScore),
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.Medium,
                )
                Slider(
                    value = settings.hotwordScore,
                    onValueChange = { score ->
                        val snapped = (score * 10f).toInt() / 10f
                        settingsStore.update { it.copy(hotwordScore = snapped) }
                    },
                    valueRange = 0.5f..3.0f,
                    steps = 24,
                )
                Text(
                    text = when {
                        modelState !is ModelDownloadState.Ready -> "Models not downloaded yet (see Home tab)"
                        isModelLoaded -> "Models loaded in RAM (~120 MB; auto-unloads after 5 min idle)"
                        else -> "Models verified on disk (currently unloaded from RAM)"
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (isModelLoaded) {
                        FilledTonalButton(
                            onClick = {
                                dictationController.unloadModelsNow()
                                onStatusMessage("Unloaded speech models from RAM")
                            },
                        ) {
                            Text("Unload RAM")
                        }
                    }
                    if (modelState is ModelDownloadState.Ready) {
                        OutlinedButton(
                            onClick = {
                                dictationController.unloadModelsNow()
                                modelManager.clearCache()
                                onStatusMessage("Cleared cached speech models")
                            },
                        ) {
                            Text("Clear Model Cache")
                        }
                    }
                }
            }
        }

        Spacer(modifier = Modifier.height(16.dp))
    }
}

@Composable
private fun ExcludedAppsDialog(
    excludedPackages: Set<String>,
    onTogglePackage: (String, Boolean) -> Unit,
    onResetDefaults: () -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    var search by remember { mutableStateOf("") }
    var manualPkg by remember { mutableStateOf("") }

    val installedApps = remember(context) {
        val pm = context.packageManager
        val launcherIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val resolved = runCatching {
            pm.queryIntentActivities(launcherIntent, PackageManager.MATCH_ALL)
        }.getOrDefault(emptyList())
        resolved.mapNotNull { info ->
            val pkg = info.activityInfo?.packageName ?: return@mapNotNull null
            if (pkg == context.packageName) return@mapNotNull null
            val label = info.loadLabel(pm)?.toString().orEmpty().ifBlank { pkg }
            InstalledAppItem(label = label, packageName = pkg)
        }.distinctBy { it.packageName }.sortedBy { it.label.lowercase() }
    }

    val filtered = remember(installedApps, search, excludedPackages) {
        val q = search.trim()
        val extraExcluded = excludedPackages
            .filter { pkg -> installedApps.none { it.packageName == pkg } }
            .sorted()
            .map { InstalledAppItem(label = it, packageName = it) }
        val combined = installedApps + extraExcluded
        if (q.isEmpty()) {
            combined.sortedByDescending { it.packageName in excludedPackages }
        } else {
            combined.filter {
                it.label.contains(q, ignoreCase = true) || it.packageName.contains(q, ignoreCase = true)
            }
        }
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Excluded Apps") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = search,
                    onValueChange = { search = it },
                    modifier = Modifier.fillMaxWidth(),
                    singleLine = true,
                    placeholder = { Text("Search installed apps…") },
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedTextField(
                        value = manualPkg,
                        onValueChange = { manualPkg = it },
                        modifier = Modifier.weight(1f),
                        singleLine = true,
                        placeholder = { Text("Add package ID…") },
                    )
                    TextButton(
                        enabled = manualPkg.trim().contains('.'),
                        onClick = {
                            onTogglePackage(manualPkg.trim(), true)
                            manualPkg = ""
                        },
                    ) {
                        Text("Add")
                    }
                }
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 300.dp),
                ) {
                    items(filtered, key = { it.packageName }) { app ->
                        val isExcluded = app.packageName in excludedPackages
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(
                                checked = isExcluded,
                                onCheckedChange = { checked -> onTogglePackage(app.packageName, checked) },
                            )
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = app.label,
                                    style = MaterialTheme.typography.bodyMedium,
                                )
                                if (app.label != app.packageName) {
                                    Text(
                                        text = app.packageName,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                Text("Done")
            }
        },
        dismissButton = {
            TextButton(onClick = onResetDefaults) {
                Text("Reset Defaults")
            }
        },
    )
}

@Composable
internal fun SettingsToggleRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Switch(checked = checked, onCheckedChange = onCheckedChange)
    }
}
