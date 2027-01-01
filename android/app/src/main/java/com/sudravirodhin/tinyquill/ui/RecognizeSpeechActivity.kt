package com.sudravirodhin.tinyquill.ui

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.os.SystemClock
import android.speech.RecognizerIntent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import com.sudravirodhin.tinyquill.TinyQuillApplication
import com.sudravirodhin.tinyquill.engine.ExternalRecognitionCallbacks
import com.sudravirodhin.tinyquill.engine.ExternalRecognitionHandle
import com.sudravirodhin.tinyquill.speech.SilenceConfig
import com.sudravirodhin.tinyquill.speech.SilenceDecision
import com.sudravirodhin.tinyquill.speech.SilenceDetector
import com.sudravirodhin.tinyquill.ui.theme.TinyQuillTheme
import java.util.concurrent.atomic.AtomicBoolean

private enum class SheetPhase {
    PREPARING,
    LISTENING,
    FINALIZING,
    NO_MATCH,
    ERROR,
    MODELS_MISSING,
}

/**
 * Lightweight bottom-sheet dialog Activity handling RecognizerIntent.ACTION_RECOGNIZE_SPEECH.
 */
class RecognizeSpeechActivity : ComponentActivity() {
    private var activeHandle: ExternalRecognitionHandle? = null
    private var phaseState = mutableStateOf(SheetPhase.PREPARING)
    private var previewState = mutableStateOf("")
    private var messageState = mutableStateOf("")
    private var rmsState = mutableFloatStateOf(0f)

    private val micPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (granted) {
            beginListening()
        } else {
            cancelAndFinish()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val prompt = intent?.getStringExtra(RecognizerIntent.EXTRA_PROMPT)
            ?.takeIf { it.isNotBlank() }
            ?: "Speak now…"

        setContent {
            TinyQuillTheme {
                val phase by phaseState
                val preview by previewState
                val message by messageState
                val rms by rmsState
                RecognizeSpeechSheet(
                    prompt = prompt,
                    phase = phase,
                    preview = preview,
                    errorMessage = message,
                    rms = rms,
                    onDone = { stopAndFinish() },
                    onRetry = { beginListening() },
                    onCancel = { cancelAndFinish() },
                    onOpenTinyQuill = {
                        startActivity(Intent(this, MainActivity::class.java))
                        cancelAndFinish()
                    },
                )
            }
        }

        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO)
            == PackageManager.PERMISSION_GRANTED
        ) {
            beginListening()
        } else {
            micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
        }
    }

    private fun beginListening() {
        val app = application as TinyQuillApplication
        if (!app.modelManager.areModelsReady()) {
            phaseState.value = SheetPhase.MODELS_MISSING
            return
        }

        activeHandle?.cancel()
        previewState.value = ""
        messageState.value = ""
        rmsState.floatValue = 0f
        phaseState.value = SheetPhase.PREPARING

        val completeSilence = intent?.getLongExtra(
            RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS,
            -1L,
        )?.takeIf { it > 0L }
        val possiblyCompleteSilence = intent?.getLongExtra(
            RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS,
            -1L,
        )?.takeIf { it > 0L }
        val minLength = intent?.getLongExtra(
            RecognizerIntent.EXTRA_SPEECH_INPUT_MINIMUM_LENGTH_MILLIS,
            -1L,
        )?.takeIf { it > 0L }

        val detector = SilenceDetector(
            config = SilenceConfig.fromIntentExtras(
                completeSilenceMs = completeSilence,
                possiblyCompleteSilenceMs = possiblyCompleteSilence,
                minLengthMs = minLength,
            ),
            startTimeMs = SystemClock.elapsedRealtime(),
        )
        val stopping = AtomicBoolean(false)

        var handle: ExternalRecognitionHandle? = null
        handle = app.dictationController.startExternalRecognition(
            ExternalRecognitionCallbacks(
                onReady = {
                    runOnUiThread {
                        if (!stopping.get()) {
                            phaseState.value = SheetPhase.LISTENING
                        }
                    }
                },
                onChunk = { rms, preview ->
                    if (stopping.get()) return@ExternalRecognitionCallbacks
                    val previewChanged = !preview.isNullOrBlank()
                    runOnUiThread {
                        rmsState.floatValue = rms
                        if (previewChanged) {
                            previewState.value = preview!!
                        }
                    }
                    when (
                        detector.onChunk(
                            nowMs = SystemClock.elapsedRealtime(),
                            rms = rms,
                            previewChanged = previewChanged,
                        )
                    ) {
                        SilenceDecision.END_OF_SPEECH -> {
                            if (stopping.compareAndSet(false, true)) {
                                runOnUiThread { phaseState.value = SheetPhase.FINALIZING }
                                handle?.stop()
                            }
                        }
                        SilenceDecision.INITIAL_SILENCE_TIMEOUT -> {
                            if (stopping.compareAndSet(false, true)) {
                                handle?.cancel()
                                activeHandle = null
                                runOnUiThread { phaseState.value = SheetPhase.NO_MATCH }
                            }
                        }
                        else -> Unit
                    }
                },
                onFinalResult = { text ->
                    activeHandle = null
                    runOnUiThread {
                        if (text.isBlank()) {
                            phaseState.value = SheetPhase.NO_MATCH
                        } else {
                            val data = Intent().apply {
                                putStringArrayListExtra(
                                    RecognizerIntent.EXTRA_RESULTS,
                                    arrayListOf(text),
                                )
                                putExtra(
                                    RecognizerIntent.EXTRA_CONFIDENCE_SCORES,
                                    floatArrayOf(1.0f),
                                )
                            }
                            setResult(Activity.RESULT_OK, data)
                            finish()
                        }
                    }
                },
                onError = { _, msg ->
                    activeHandle = null
                    runOnUiThread {
                        messageState.value = msg
                        phaseState.value = SheetPhase.ERROR
                    }
                },
            ),
        )
        activeHandle = handle
    }

    private fun stopAndFinish() {
        val handle = activeHandle ?: return
        phaseState.value = SheetPhase.FINALIZING
        handle.stop()
    }

    private fun cancelAndFinish() {
        activeHandle?.cancel()
        activeHandle = null
        setResult(Activity.RESULT_CANCELED)
        finish()
    }

    override fun onDestroy() {
        activeHandle?.cancel()
        activeHandle = null
        super.onDestroy()
    }
}

@Composable
private fun RecognizeSpeechSheet(
    prompt: String,
    phase: SheetPhase,
    preview: String,
    errorMessage: String,
    rms: Float,
    onDone: () -> Unit,
    onRetry: () -> Unit,
    onCancel: () -> Unit,
    onOpenTinyQuill: () -> Unit,
) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .clickable(
                indication = null,
                interactionSource = remember { MutableInteractionSource() },
                onClick = onCancel,
            ),
        contentAlignment = Alignment.BottomCenter,
    ) {
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(
                    indication = null,
                    interactionSource = remember { MutableInteractionSource() },
                    onClick = {},
                ),
            shape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp),
            tonalElevation = 6.dp,
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 24.dp, vertical = 20.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Box(
                    modifier = Modifier
                        .size(width = 36.dp, height = 4.dp)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.outlineVariant),
                )
                Text(
                    text = when (phase) {
                        SheetPhase.PREPARING -> "Loading offline model…"
                        SheetPhase.LISTENING -> prompt
                        SheetPhase.FINALIZING -> "Finishing…"
                        SheetPhase.NO_MATCH -> "Didn't catch that"
                        SheetPhase.ERROR -> "Speech error"
                        SheetPhase.MODELS_MISSING -> "Models not downloaded"
                    },
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )

                when (phase) {
                    SheetPhase.LISTENING -> {
                        LinearProgressIndicator(
                            progress = { (rms * 5f).coerceIn(0.05f, 1f) },
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(6.dp)
                                .clip(CircleShape),
                        )
                        if (preview.isNotBlank()) {
                            Text(
                                text = preview,
                                style = MaterialTheme.typography.bodyLarge,
                                color = MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                    SheetPhase.PREPARING, SheetPhase.FINALIZING -> {
                        LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                    }
                    SheetPhase.ERROR -> {
                        Text(
                            text = errorMessage,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                    SheetPhase.MODELS_MISSING -> {
                        Text(
                            text = "Open TinyQuill once to download the offline speech models (~35 MB).",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    SheetPhase.NO_MATCH -> {
                        Text(
                            text = "Tap Retry to speak again.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(12.dp, Alignment.End),
                ) {
                    OutlinedButton(onClick = onCancel) {
                        Text("Cancel")
                    }
                    when (phase) {
                        SheetPhase.LISTENING -> {
                            Button(onClick = onDone) {
                                Text("Done")
                            }
                        }
                        SheetPhase.NO_MATCH, SheetPhase.ERROR -> {
                            Button(onClick = onRetry) {
                                Text("Retry")
                            }
                        }
                        SheetPhase.MODELS_MISSING -> {
                            Button(onClick = onOpenTinyQuill) {
                                Text("Open TinyQuill")
                            }
                        }
                        else -> Unit
                    }
                }
                Spacer(modifier = Modifier.height(4.dp))
            }
        }
    }
}
