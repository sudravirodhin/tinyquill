package com.sudravirodhin.tinyquill.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.sudravirodhin.tinyquill.engine.DictationController
import com.sudravirodhin.tinyquill.models.ModelDownloadState
import com.sudravirodhin.tinyquill.models.ModelManager
import com.sudravirodhin.tinyquill.overlay.PillState
import com.sudravirodhin.tinyquill.settings.SettingsStore
import com.sudravirodhin.tinyquill.text.TextFormatting
import kotlinx.coroutines.launch

@Composable
fun HomeScreen(
    modelManager: ModelManager,
    settingsStore: SettingsStore,
    dictationController: DictationController,
    permissions: PermissionSnapshot,
    onRequestMicPermission: () -> Unit,
    onOpenOverlaySettings: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenAppDetails: () -> Unit,
    onRequestBatteryExemption: () -> Unit,
) {
    val modelState by modelManager.state.collectAsState()
    val settings by settingsStore.settings.collectAsState()
    val pillState by dictationController.pillState.collectAsState()
    val isModelLoaded by dictationController.isModelLoaded.collectAsState()
    val scope = rememberCoroutineScope()

    var scratchpadText by remember { mutableStateOf("") }
    var showRestrictedHint by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        ModelCard(
            state = modelState,
            isModelLoaded = isModelLoaded,
            onDownload = { scope.launch { modelManager.downloadModels() } },
            onClearCache = {
                dictationController.unloadModelsNow()
                modelManager.clearCache()
            },
            onUnloadRam = { dictationController.unloadModelsNow() },
        )

        PermissionChecklistCard(
            permissions = permissions,
            showRestrictedHint = showRestrictedHint,
            onToggleRestrictedHint = { showRestrictedHint = !showRestrictedHint },
            onRequestMic = onRequestMicPermission,
            onOpenOverlay = onOpenOverlaySettings,
            onOpenAccessibility = onOpenAccessibilitySettings,
            onOpenAppDetails = onOpenAppDetails,
            onRequestBattery = onRequestBatteryExemption,
        )

        TestScratchpadCard(
            text = scratchpadText,
            onTextChange = { scratchpadText = it },
            pillState = pillState,
            canDictate = permissions.hasMic && modelState is ModelDownloadState.Ready,
            onToggleDictation = {
                dictationController.toggleDictation { dictated ->
                    val spliced = TextFormatting.spliceAtCursor(
                        existingText = scratchpadText,
                        selStart = scratchpadText.length,
                        selEnd = scratchpadText.length,
                        dictatedText = dictated,
                        autoLeadingSpace = settings.autoLeadingSpace,
                        trailingSpace = settings.trailingSpace,
                    )
                    scratchpadText = spliced.newText
                }
            },
            onCancelDictation = { dictationController.cancelDictation() },
            onClear = { scratchpadText = "" },
        )

        Spacer(modifier = Modifier.height(16.dp))
    }
}

@Composable
private fun ModelCard(
    state: ModelDownloadState,
    isModelLoaded: Boolean,
    onDownload: () -> Unit,
    onClearCache: () -> Unit,
    onUnloadRam: () -> Unit,
) {
    ElevatedCard(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.elevatedCardColors(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = "1. Speech Models (English STT)",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )
            when (state) {
                is ModelDownloadState.NotDownloaded -> {
                    Text(
                        text = "Downloads TinyASR (en-ru-uk, ~33 MB) + Silero VAD (~2 MB) once with SHA-256 verification. Runs 100% offline afterward.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Button(onClick = onDownload) {
                        Text("Download Models (~35 MB)")
                    }
                }
                is ModelDownloadState.Downloading -> {
                    Text(
                        text = "Downloading ${state.fileName} (${(state.progress * 100).toInt()}%)…",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    LinearProgressIndicator(
                        progress = { state.progress.coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                is ModelDownloadState.Ready -> {
                    Text(
                        text = if (isModelLoaded) {
                            "SHA-256 verified · Models loaded in RAM (auto-unloads after 5 min idle)"
                        } else {
                            "SHA-256 verified · Ready on disk (loads on demand)"
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (isModelLoaded) {
                            FilledTonalButton(onClick = onUnloadRam) {
                                Text("Unload RAM")
                            }
                        }
                        OutlinedButton(onClick = onClearCache) {
                            Text("Clear Cache")
                        }
                    }
                }
                is ModelDownloadState.Error -> {
                    Text(
                        text = "Download failed: ${state.message}",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.error,
                    )
                    Button(onClick = onDownload) {
                        Text("Retry Download")
                    }
                }
            }
        }
    }
}

@Composable
private fun PermissionChecklistCard(
    permissions: PermissionSnapshot,
    showRestrictedHint: Boolean,
    onToggleRestrictedHint: () -> Unit,
    onRequestMic: () -> Unit,
    onOpenOverlay: () -> Unit,
    onOpenAccessibility: () -> Unit,
    onOpenAppDetails: () -> Unit,
    onRequestBattery: () -> Unit,
) {
    ElevatedCard(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = "2. Permissions Checklist",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )

            PermissionRow(
                title = "Microphone",
                subtitle = "Opens only while actively dictating (Open-on-Press)",
                granted = permissions.hasMic,
                actionLabel = "Grant",
                onAction = onRequestMic,
            )
            HorizontalDivider()

            PermissionRow(
                title = "Display over other apps",
                subtitle = "Shows the floating dictation button over editable fields",
                granted = permissions.hasOverlay,
                actionLabel = "Enable",
                onAction = onOpenOverlay,
            )
            HorizontalDivider()

            PermissionRow(
                title = "Accessibility Service",
                subtitle = "Detects non-password text fields, lifts above keyboard, and inserts text",
                granted = permissions.hasAccessibility,
                actionLabel = "Settings",
                onAction = onOpenAccessibility,
            )

            if (!permissions.hasAccessibility) {
                TextButton(onClick = onToggleRestrictedHint) {
                    Text(
                        if (showRestrictedHint) {
                            "Hide Android 15–17 Restricted Settings help"
                        } else {
                            "Blocked by \"Restricted setting\" on Android 15–17?"
                        },
                    )
                }
                if (showRestrictedHint) {
                    Text(
                        text = "For sideloaded APKs, Android requires one-time approval: tap Open App Info below → tap the ⋮ menu (top-right) → Allow restricted settings → return to Accessibility Settings and enable TinyQuill Dictation.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    FilledTonalButton(onClick = onOpenAppDetails) {
                        Text("Open App Info")
                    }
                }
            }
            HorizontalDivider()

            PermissionRow(
                title = "Battery Unrestricted (recommended)",
                subtitle = "Prevents Android from killing the overlay mid-dictation",
                granted = permissions.hasBatteryExemption,
                actionLabel = "Allow",
                onAction = onRequestBattery,
            )
        }
    }
}

@Composable
private fun PermissionRow(
    title: String,
    subtitle: String,
    granted: Boolean,
    actionLabel: String,
    onAction: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(
                text = if (granted) "✓ $title" else "• $title",
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = FontWeight.Medium,
                color = if (granted) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (!granted) {
            FilledTonalButton(onClick = onAction) {
                Text(actionLabel)
            }
        }
    }
}

@Composable
private fun TestScratchpadCard(
    text: String,
    onTextChange: (String) -> Unit,
    pillState: PillState,
    canDictate: Boolean,
    onToggleDictation: () -> Unit,
    onCancelDictation: () -> Unit,
    onClear: () -> Unit,
) {
    val isListening = pillState is PillState.Listening || pillState is PillState.LoadingModel
    val statusLine = when (pillState) {
        is PillState.LoadingModel -> "Loading offline model…"
        is PillState.Listening -> pillState.preview.ifBlank { "Listening… speak now" }
        is PillState.Finalizing -> "Finalizing transcript…"
        is PillState.Error -> pillState.message
        else -> "Tap Start Dictation to test offline STT here"
    }

    ElevatedCard(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = "3. Test Dictation Scratchpad",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = statusLine,
                style = MaterialTheme.typography.bodySmall,
                color = if (pillState is PillState.Error) {
                    MaterialTheme.colorScheme.error
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant
                },
            )
            OutlinedTextField(
                value = text,
                onValueChange = onTextChange,
                modifier = Modifier.fillMaxWidth(),
                minLines = 3,
                maxLines = 6,
                placeholder = { Text("Dictated text will appear here…") },
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = onToggleDictation,
                    enabled = canDictate && pillState !is PillState.Finalizing,
                ) {
                    Text(if (isListening) "Stop" else "Start Dictation")
                }
                if (isListening) {
                    OutlinedButton(onClick = onCancelDictation) {
                        Text("Cancel")
                    }
                }
                if (text.isNotEmpty()) {
                    TextButton(onClick = onClear) {
                        Text("Clear")
                    }
                }
            }
        }
    }
}
