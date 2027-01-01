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
import androidx.compose.material3.Checkbox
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
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.sudravirodhin.tinyquill.audio.MicRecorder
import com.sudravirodhin.tinyquill.engine.DictationController
import com.sudravirodhin.tinyquill.models.ModelDownloadState
import com.sudravirodhin.tinyquill.models.ModelManager
import com.sudravirodhin.tinyquill.nativebridge.TeachEvaluateDto
import com.sudravirodhin.tinyquill.settings.SettingsStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun TeachWordScreen(
    modelManager: ModelManager,
    settingsStore: SettingsStore,
    dictationController: DictationController,
    hasMicPermission: Boolean,
    onRequestMicPermission: () -> Unit,
    onDictionaryUpdated: () -> Unit,
    onStatusMessage: (String) -> Unit,
) {
    val modelState by modelManager.state.collectAsState()
    val scope = rememberCoroutineScope()
    val recorder = remember { MicRecorder() }

    var targetWord by remember { mutableStateOf("") }
    var take1 by remember { mutableStateOf<ShortArray?>(null) }
    var take2 by remember { mutableStateOf<ShortArray?>(null) }
    var take3 by remember { mutableStateOf<ShortArray?>(null) }

    var recordingTakeIndex by remember { mutableIntStateOf(-1) }
    var liveRms by remember { mutableFloatStateOf(0f) }
    val activeChunks = remember { ArrayList<ShortArray>() }

    var evaluating by remember { mutableStateOf(false) }
    var evaluation by remember { mutableStateOf<TeachEvaluateDto?>(null) }
    val selectedCandidates = remember { mutableStateMapOf<String, Boolean>() }

    DisposableEffect(Unit) {
        onDispose {
            recorder.stop()
        }
    }

    fun startTake(index: Int) {
        if (!hasMicPermission) {
            onRequestMicPermission()
            return
        }
        if (recordingTakeIndex != -1) return
        activeChunks.clear()
        recordingTakeIndex = index
        liveRms = 0f
        recorder.start(
            onPcmChunk = { pcm, len, rms ->
                synchronized(activeChunks) {
                    activeChunks.add(pcm.copyOf(len))
                }
                liveRms = rms
            },
            onError = { err ->
                recordingTakeIndex = -1
                onStatusMessage(err.message ?: "Mic capture failed")
            },
        )
    }

    fun stopTake() {
        val idx = recordingTakeIndex
        if (idx == -1) return
        recorder.stop()
        recordingTakeIndex = -1
        liveRms = 0f

        val combined = synchronized(activeChunks) {
            val total = activeChunks.sumOf { it.size }
            val out = ShortArray(total)
            var offset = 0
            for (chunk in activeChunks) {
                chunk.copyInto(out, offset)
                offset += chunk.size
            }
            activeChunks.clear()
            out
        }

        if (combined.size < MicRecorder.SAMPLE_RATE_HZ / 4) {
            onStatusMessage("Take ${idx + 1} was too short — please speak clearly and try again")
            return
        }
        when (idx) {
            0 -> take1 = combined
            1 -> take2 = combined
            2 -> take3 = combined
        }
        evaluation = null
    }

    val takes = listOf(take1, take2, take3)
    val prompts = listOf(
        "Take 1: Say the word clearly by itself",
        "Take 2: Say it in a short phrase (e.g. \"open <word>\")",
        "Take 3: Say it at your natural speaking pace",
    )
    val modelsReady = modelState is ModelDownloadState.Ready
    val hasAnyTake = takes.any { it != null }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = "Teach Word (3-Take Trainer)",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Record up to 3 quick spoken takes of a name, acronym, or technical term. TinyQuill compares hotword-boosted vs. raw offline recognition and proposes safe replacement rules.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = targetWord,
                    onValueChange = {
                        targetWord = it
                        evaluation = null
                    },
                    modifier = Modifier.fillMaxWidth(),
                    singleLine = true,
                    label = { Text("Target word or phrase") },
                    placeholder = { Text("e.g. TinyQuill, Kubernetes, Syncthing") },
                )

                if (!modelsReady) {
                    Text(
                        text = "Download the offline speech models on the Home tab before evaluating takes.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        }

        // 3 Take cards
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = "Spoken Takes",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )

                takes.forEachIndexed { idx, pcm ->
                    val isThisRecording = recordingTakeIndex == idx
                    val durationSec = if (pcm != null) {
                        pcm.size.toFloat() / MicRecorder.SAMPLE_RATE_HZ
                    } else {
                        0f
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                            Text(
                                text = prompts[idx],
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                            )
                            Text(
                                text = when {
                                    isThisRecording -> "Recording… tap Stop when done"
                                    pcm != null -> "Recorded (%.1fs)".format(durationSec)
                                    else -> "Not recorded yet"
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = if (pcm != null) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                            )
                        }
                        if (isThisRecording) {
                            Button(onClick = { stopTake() }) {
                                Text("Stop")
                            }
                        } else {
                            FilledTonalButton(
                                enabled = recordingTakeIndex == -1 && !evaluating,
                                onClick = { startTake(idx) },
                            ) {
                                Text(if (pcm != null) "Redo" else "Record")
                            }
                        }
                    }

                    if (isThisRecording) {
                        LinearProgressIndicator(
                            progress = { (liveRms * 5f).coerceIn(0.05f, 1f) },
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }

                    if (idx < 2) {
                        HorizontalDivider()
                    }
                }

                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(
                        enabled = modelsReady && targetWord.trim().isNotEmpty() &&
                            hasAnyTake && recordingTakeIndex == -1 && !evaluating,
                        onClick = {
                            scope.launch {
                                evaluating = true
                                val res = runCatching {
                                    dictationController.evaluateTeachTakes(
                                        targetWord = targetWord.trim(),
                                        take1Pcm16 = take1,
                                        take2Pcm16 = take2,
                                        take3Pcm16 = take3,
                                    )
                                }
                                evaluating = false
                                res.onSuccess { dto ->
                                    evaluation = dto
                                    selectedCandidates.clear()
                                    for (cand in dto.candidates) {
                                        selectedCandidates[cand.heard] = cand.selectedByDefault
                                    }
                                }.onFailure { err ->
                                    onStatusMessage(err.message ?: "Evaluation failed")
                                }
                            }
                        },
                    ) {
                        Text(if (evaluating) "Evaluating…" else "Evaluate Takes")
                    }

                    if (hasAnyTake || evaluation != null) {
                        TextButton(
                            enabled = recordingTakeIndex == -1 && !evaluating,
                            onClick = {
                                take1 = null
                                take2 = null
                                take3 = null
                                evaluation = null
                                selectedCandidates.clear()
                            },
                        ) {
                            Text("Reset")
                        }
                    }
                }
            }
        }

        // Results card
        evaluation?.let { result ->
            ElevatedCard(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        text = "Evaluation Results",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        text = "Hotword exact matches: ${result.hotwordExactMatches} / ${result.takesCompleted}",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.primary,
                    )

                    result.takes.forEachIndexed { idx, take ->
                        if (take != null) {
                            Text(
                                text = "Take ${idx + 1}: hotword=\"${take.heardWithHotword}\" · raw=\"${take.heardWithoutHotword}\"",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }

                    if (result.candidates.isNotEmpty()) {
                        HorizontalDivider()
                        Text(
                            text = "Proposed Replacement Rules",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                        )
                        result.candidates.forEach { cand ->
                            val checked = selectedCandidates[cand.heard] ?: cand.selectedByDefault
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Checkbox(
                                    checked = checked,
                                    onCheckedChange = { selectedCandidates[cand.heard] = it },
                                )
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = "${cand.heard} => ${cand.target}",
                                        style = MaterialTheme.typography.bodyMedium,
                                        fontWeight = FontWeight.Medium,
                                    )
                                    val riskLabel = if (cand.riskReason != null) {
                                        "⚠ ${cand.riskKind}: ${cand.riskReason}"
                                    } else {
                                        "Safe (hotword ×${cand.seenWithHotword}, raw ×${cand.seenWithoutHotword})"
                                    }
                                    Text(
                                        text = riskLabel,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = if (cand.riskReason != null) {
                                            MaterialTheme.colorScheme.error
                                        } else {
                                            MaterialTheme.colorScheme.onSurfaceVariant
                                        },
                                    )
                                }
                            }
                        }
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(
                            onClick = {
                                scope.launch {
                                    val lines = buildList {
                                        add(result.target)
                                        for (cand in result.candidates) {
                                            if (selectedCandidates[cand.heard] == true) {
                                                add("${cand.heard} => ${cand.target}")
                                            }
                                        }
                                    }
                                    val added = withContext(Dispatchers.IO) {
                                        settingsStore.appendDictionaryLines(lines, syncToLinkedSaf = true)
                                    }
                                    onDictionaryUpdated()
                                    onStatusMessage(
                                        if (added > 0) {
                                            "Saved $added new line(s) to dictionary.txt"
                                        } else {
                                            "All selected rules already exist in dictionary.txt"
                                        },
                                    )
                                }
                            },
                        ) {
                            Text("Save to Dictionary")
                        }
                        OutlinedButton(onClick = { evaluation = null }) {
                            Text("Dismiss")
                        }
                    }
                }
            }
        }

        Spacer(modifier = Modifier.height(16.dp))
    }
}
