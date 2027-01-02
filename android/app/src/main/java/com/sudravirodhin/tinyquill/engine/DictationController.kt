package com.sudravirodhin.tinyquill.engine

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentCallbacks2
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.speech.SpeechRecognizer
import android.widget.Toast
import androidx.core.content.ContextCompat
import com.sudravirodhin.tinyquill.R
import com.sudravirodhin.tinyquill.audio.EarconPlayer
import com.sudravirodhin.tinyquill.audio.MicRecorder
import com.sudravirodhin.tinyquill.models.ModelManager
import com.sudravirodhin.tinyquill.nativebridge.DefaultNativeBridge
import com.sudravirodhin.tinyquill.nativebridge.DictionaryStatsDto
import com.sudravirodhin.tinyquill.nativebridge.HistoryEntryDto
import com.sudravirodhin.tinyquill.nativebridge.NativeBridge
import com.sudravirodhin.tinyquill.nativebridge.ScanSuggestionsDto
import com.sudravirodhin.tinyquill.nativebridge.TeachEvaluateDto
import com.sudravirodhin.tinyquill.overlay.PillState
import com.sudravirodhin.tinyquill.overlay.PillStateMachine
import com.sudravirodhin.tinyquill.service.DictationForegroundService
import com.sudravirodhin.tinyquill.service.TinyQuillAccessibilityService
import com.sudravirodhin.tinyquill.settings.SettingsStore
import com.sudravirodhin.tinyquill.text.TextFormatting
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

data class ExternalRecognitionCallbacks(
    val onReady: () -> Unit,
    val onChunk: (rms: Float, preview: String?) -> Unit,
    val onFinalResult: (text: String) -> Unit,
    val onError: (code: Int, message: String) -> Unit,
)

interface ExternalRecognitionHandle {
    fun stop()
    fun cancel()
}

data class InsertionOutcome(
    val inserted: Boolean,
    val previousText: String? = null,
    val insertedText: String = "",
)

class DictationController(
    private val context: Context,
    private val modelManager: ModelManager,
    private val settingsStore: SettingsStore,
    private val nativeBridge: NativeBridge = DefaultNativeBridge,
) {
    private val asrDispatcher = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "tinyquill-asr").apply { isDaemon = true }
    }.asCoroutineDispatcher()

    private val scope = CoroutineScope(SupervisorJob() + asrDispatcher)
    private val mainHandler = Handler(Looper.getMainLooper())
    private val micRecorder = MicRecorder()
    private val earconPlayer = EarconPlayer()

    @Volatile
    private var activeExternalHandle: ExternalRecognitionHandle? = null

    private val _pillState = MutableStateFlow<PillState>(PillState.Hidden)
    val pillState: StateFlow<PillState> = _pillState.asStateFlow()

    private val _lastTranscript = MutableStateFlow<String?>(null)
    val lastTranscript: StateFlow<String?> = _lastTranscript.asStateFlow()

    private val _isModelLoaded = MutableStateFlow(false)
    val isModelLoaded: StateFlow<Boolean> = _isModelLoaded.asStateFlow()

    @Volatile
    private var engineHandle: Long = 0L

    @Volatile
    private var activeSessionHandle: Long = 0L

    @Volatile
    private var hasEditableFocus: Boolean = false

    @Volatile
    private var isSensitiveField: Boolean = false

    @Volatile
    private var dismissedForCurrentField: Boolean = false

    @Volatile
    private var scratchpadSink: ((String) -> Unit)? = null

    private var idleUnloadJob: Job? = null
    private var autoFixDismissJob: Job? = null

    init {
        scope.launch {
            settingsStore.settings.collect { settings ->
                val current = _pillState.value
                if (current is PillState.Hidden || current is PillState.EdgeTab || current is PillState.Idle) {
                    _pillState.value = PillStateMachine.restingState(
                        hasEditableFocus = hasEditableFocus,
                        isSensitiveField = isSensitiveField,
                        alwaysShowEdgeTab = settings.alwaysShowEdgeTab,
                        dismissedForCurrentField = dismissedForCurrentField,
                    )
                }
            }
        }
    }

    fun updateFocusState(
        hasEditableFocus: Boolean,
        isSensitiveField: Boolean,
        dismissedForCurrentField: Boolean = false,
    ) {
        this.hasEditableFocus = hasEditableFocus
        this.isSensitiveField = isSensitiveField
        this.dismissedForCurrentField = dismissedForCurrentField
        val settings = settingsStore.settings.value
        _pillState.value = PillStateMachine.onFocusChanged(
            current = _pillState.value,
            hasEditableFocus = hasEditableFocus,
            isSensitiveField = isSensitiveField,
            alwaysShowEdgeTab = settings.alwaysShowEdgeTab,
            dismissedForCurrentField = dismissedForCurrentField,
        )
    }

    fun dismissForCurrentField() {
        dismissedForCurrentField = true
        val current = _pillState.value
        if (current is PillState.Idle || current is PillState.EdgeTab) {
            _pillState.value = PillState.Hidden
        }
    }

    fun startDictation(scratchpadCallback: ((String) -> Unit)? = null) {
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO)
            != PackageManager.PERMISSION_GRANTED
        ) {
            showTransientError("Microphone permission required")
            return
        }
        if (!modelManager.areModelsReady()) {
            showTransientError("Download speech models first")
            return
        }

        val current = _pillState.value
        if (current is PillState.Listening || current is PillState.LoadingModel || current is PillState.Finalizing) {
            return
        }

        // Release any external RecognitionService / speech-sheet capture cleanly first.
        activeExternalHandle?.cancel()
        activeExternalHandle = null

        autoFixDismissJob?.cancel()
        idleUnloadJob?.cancel()
        scratchpadSink = scratchpadCallback

        _pillState.value = PillStateMachine.onStartRequested(
            current = current,
            modelLoaded = engineHandle != 0L,
        )
        vibrateTick(durationMs = 18L)
        if (settingsStore.settings.value.earconsEnabled) {
            earconPlayer.playStart()
        }
        DictationForegroundService.startWithTrampolineFallback(context)

        scope.launch {
            try {
                // Reload linked SAF dictionary if Syncthing/Drive updated it since last session.
                runCatching { settingsStore.syncFromLinkedSafIfNewer(force = false) }
                val handle = ensureModelsLoadedLocked()
                val settings = settingsStore.settings.value
                val dictText = settingsStore.readDictionaryText()
                val session = nativeBridge.sessionStart(
                    engineHandle = handle,
                    dictText = dictText,
                    hotwordScore = settings.hotwordScore,
                    trailingEllipsis = settings.trailingEllipsis,
                )
                activeSessionHandle = session
                _pillState.value = PillState.Listening(preview = "", rms = 0f)

                micRecorder.start(
                    onPcmChunk = { pcm, len, rms ->
                        // Copy chunk because MicRecorder reuses its buffer on the audio thread.
                        val copy = pcm.copyOf(len)
                        scope.launch {
                            val active = activeSessionHandle
                            if (active == 0L) return@launch
                            try {
                                val preview = nativeBridge.sessionPushPcm16(active, copy, copy.size)
                                val state = _pillState.value
                                val nextPreview = if (preview != null) {
                                    TextFormatting.formatTrailingPreview(preview)
                                } else if (state is PillState.Listening) {
                                    state.preview
                                } else {
                                    ""
                                }
                                _pillState.value = PillStateMachine.onPreviewUpdate(state, nextPreview, rms)
                            } catch (e: Throwable) {
                                failActiveSessionLocked(e.message ?: "Transcription error")
                            }
                        }
                    },
                    onError = { err ->
                        scope.launch {
                            failActiveSessionLocked(err.message ?: "Microphone capture failed")
                        }
                    },
                )
            } catch (e: Throwable) {
                failActiveSessionLocked(e.message ?: "Failed to start dictation")
            }
        }
    }

    fun stopDictation() {
        val current = _pillState.value
        if (current !is PillState.Listening && current !is PillState.LoadingModel) return

        _pillState.value = PillStateMachine.onStopRequested(current)
        micRecorder.stop()
        DictationForegroundService.stop(context)

        scope.launch {
            val session = activeSessionHandle
            activeSessionHandle = 0L
            if (session == 0L) {
                resetToResting()
                return@launch
            }
            try {
                val result = nativeBridge.sessionFinish(session)
                scheduleIdleUnload()

                val cleanText = result.text.trim()
                if (cleanText.isNotEmpty()) {
                    _lastTranscript.value = cleanText
                    runCatching {
                        nativeBridge.historyAppend(
                            historyPath = settingsStore.historyFile.absolutePath,
                            text = cleanText,
                            durationMs = result.durationMs,
                        )
                    }

                    val outcome = deliverText(cleanText)
                    vibrateTick(durationMs = 24L)
                    if (settingsStore.settings.value.earconsEnabled) {
                        earconPlayer.playStop()
                    }

                    val settings = settingsStore.settings.value
                    val nextState = PillStateMachine.onFinished(
                        autoFixes = result.autoFixes,
                        previousText = outcome.previousText,
                        insertedText = outcome.insertedText,
                        hasEditableFocus = hasEditableFocus,
                        isSensitiveField = isSensitiveField,
                        alwaysShowEdgeTab = settings.alwaysShowEdgeTab,
                        dismissedForCurrentField = dismissedForCurrentField,
                    )
                    _pillState.value = nextState

                    if (nextState is PillState.AutoFixChip) {
                        scheduleAutoFixDismiss()
                    }
                } else {
                    resetToResting()
                }
            } catch (e: Throwable) {
                failActiveSessionLocked(e.message ?: "Finalization failed")
            } finally {
                scratchpadSink = null
            }
        }
    }

    fun cancelDictation() {
        micRecorder.stop()
        DictationForegroundService.stop(context)
        scratchpadSink = null
        scope.launch {
            val session = activeSessionHandle
            activeSessionHandle = 0L
            if (session != 0L) {
                runCatching { nativeBridge.sessionCancel(session) }
            }
            scheduleIdleUnload()
            resetToResting()
        }
    }

    fun toggleDictation(scratchpadCallback: ((String) -> Unit)? = null) {
        when (_pillState.value) {
            is PillState.Listening, is PillState.LoadingModel -> stopDictation()
            is PillState.Finalizing -> Unit
            else -> startDictation(scratchpadCallback)
        }
    }

    fun undoAutoFix() {
        val state = _pillState.value
        if (state !is PillState.AutoFixChip) return
        autoFixDismissJob?.cancel()

        val previous = state.previousText
        if (previous != null) {
            mainHandler.post {
                TinyQuillAccessibilityService.activeInstance?.restorePreviousText(previous)
            }
        }
        resetToResting()
    }

    fun ignoreAutoFix() {
        val state = _pillState.value
        if (state !is PillState.AutoFixChip) return
        autoFixDismissJob?.cancel()

        val heard = state.autoFix.heard
        scope.launch {
            runCatching { settingsStore.appendIgnoreRule(heard) }
            resetToResting()
        }
    }

    fun dismissAutoFixChip() {
        autoFixDismissJob?.cancel()
        if (_pillState.value is PillState.AutoFixChip) {
            resetToResting()
        }
    }

    fun playTestEarcon() {
        earconPlayer.playStart()
    }

    /**
     * Starts an offline recognition session shared by RecognitionService and
     * ACTION_RECOGNIZE_SPEECH. Shares the single loaded tinyasr engine, reloads
     * dictionary.txt (including linked SAF file), applies trailing_ellipsis,
     * and logs finalized results to history.jsonl.
     */
    fun startExternalRecognition(
        callbacks: ExternalRecognitionCallbacks,
    ): ExternalRecognitionHandle {
        val noOpHandle = object : ExternalRecognitionHandle {
            override fun stop() = Unit
            override fun cancel() = Unit
        }
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO)
            != PackageManager.PERMISSION_GRANTED
        ) {
            callbacks.onError(
                SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS,
                "Microphone permission required",
            )
            return noOpHandle
        }
        if (!modelManager.areModelsReady()) {
            callbacks.onError(
                SpeechRecognizer.ERROR_CLIENT,
                "Download speech models in TinyQuill first",
            )
            return noOpHandle
        }

        val current = _pillState.value
        if (current is PillState.Listening || current is PillState.LoadingModel || current is PillState.Finalizing) {
            callbacks.onError(
                SpeechRecognizer.ERROR_RECOGNIZER_BUSY,
                "TinyQuill is already listening",
            )
            return noOpHandle
        }

        activeExternalHandle?.cancel()

        val externalMic = MicRecorder()
        val done = AtomicBoolean(false)
        val stopRequested = AtomicBoolean(false)
        val cancelled = AtomicBoolean(false)
        val sessionHandle = AtomicLong(0L)

        val handle = object : ExternalRecognitionHandle {
            override fun stop() {
                if (!done.compareAndSet(false, true)) return
                val self = this
                stopRequested.set(true)
                externalMic.stop()
                scope.launch {
                    val active = sessionHandle.getAndSet(0L)
                    if (activeExternalHandle === self) {
                        activeExternalHandle = null
                    }
                    if (active == 0L) {
                        callbacks.onFinalResult("")
                        return@launch
                    }
                    try {
                        val result = nativeBridge.sessionFinish(active)
                        scheduleIdleUnload()
                        val cleanText = result.text.trim()
                        if (cleanText.isNotEmpty()) {
                            _lastTranscript.value = cleanText
                            runCatching {
                                nativeBridge.historyAppend(
                                    historyPath = settingsStore.historyFile.absolutePath,
                                    text = cleanText,
                                    durationMs = result.durationMs,
                                )
                            }
                        }
                        callbacks.onFinalResult(cleanText)
                    } catch (e: Throwable) {
                        scheduleIdleUnload()
                        callbacks.onError(
                            SpeechRecognizer.ERROR_CLIENT,
                            e.message ?: "Finalization failed",
                        )
                    }
                }
            }

            override fun cancel() {
                if (!done.compareAndSet(false, true)) return
                val self = this
                cancelled.set(true)
                externalMic.stop()
                scope.launch {
                    val active = sessionHandle.getAndSet(0L)
                    if (activeExternalHandle === self) {
                        activeExternalHandle = null
                    }
                    if (active != 0L) {
                        runCatching { nativeBridge.sessionCancel(active) }
                    }
                    scheduleIdleUnload()
                }
            }
        }

        activeExternalHandle = handle
        idleUnloadJob?.cancel()

        scope.launch {
            try {
                runCatching { settingsStore.syncFromLinkedSafIfNewer(force = false) }
                val engine = ensureModelsLoadedLocked()
                if (cancelled.get()) {
                    scheduleIdleUnload()
                    return@launch
                }
                val settings = settingsStore.settings.value
                val dictText = settingsStore.readDictionaryText()
                val session = nativeBridge.sessionStart(
                    engineHandle = engine,
                    dictText = dictText,
                    hotwordScore = settings.hotwordScore,
                    trailingEllipsis = settings.trailingEllipsis,
                )
                sessionHandle.set(session)

                if (cancelled.get()) {
                    val active = sessionHandle.getAndSet(0L)
                    if (active != 0L) {
                        runCatching { nativeBridge.sessionCancel(active) }
                    }
                    scheduleIdleUnload()
                    return@launch
                }
                if (stopRequested.get()) {
                    val active = sessionHandle.getAndSet(0L)
                    if (active != 0L) {
                        val result = nativeBridge.sessionFinish(active)
                        scheduleIdleUnload()
                        callbacks.onFinalResult(result.text.trim())
                    }
                    return@launch
                }

                callbacks.onReady()
                externalMic.start(
                    onPcmChunk = { pcm, len, rms ->
                        if (done.get()) return@start
                        val copy = pcm.copyOf(len)
                        scope.launch {
                            if (done.get()) return@launch
                            val active = sessionHandle.get()
                            if (active == 0L) return@launch
                            try {
                                val preview = nativeBridge.sessionPushPcm16(active, copy, copy.size)
                                callbacks.onChunk(rms, preview)
                            } catch (e: Throwable) {
                                if (done.compareAndSet(false, true)) {
                                    externalMic.stop()
                                    val failedSession = sessionHandle.getAndSet(0L)
                                    if (failedSession != 0L) {
                                        runCatching { nativeBridge.sessionCancel(failedSession) }
                                    }
                                    if (activeExternalHandle === handle) {
                                        activeExternalHandle = null
                                    }
                                    scheduleIdleUnload()
                                    callbacks.onError(
                                        SpeechRecognizer.ERROR_CLIENT,
                                        e.message ?: "Transcription error",
                                    )
                                }
                            }
                        }
                    },
                    onError = { err ->
                        scope.launch {
                            if (done.compareAndSet(false, true)) {
                                externalMic.stop()
                                val failedSession = sessionHandle.getAndSet(0L)
                                if (failedSession != 0L) {
                                    runCatching { nativeBridge.sessionCancel(failedSession) }
                                }
                                if (activeExternalHandle === handle) {
                                    activeExternalHandle = null
                                }
                                scheduleIdleUnload()
                                callbacks.onError(
                                    SpeechRecognizer.ERROR_AUDIO,
                                    err.message ?: "Microphone capture failed",
                                )
                            }
                        }
                    },
                )
            } catch (e: Throwable) {
                if (done.compareAndSet(false, true)) {
                    externalMic.stop()
                    val failedSession = sessionHandle.getAndSet(0L)
                    if (failedSession != 0L) {
                        runCatching { nativeBridge.sessionCancel(failedSession) }
                    }
                    if (activeExternalHandle === handle) {
                        activeExternalHandle = null
                    }
                    scheduleIdleUnload()
                    callbacks.onError(
                        SpeechRecognizer.ERROR_CLIENT,
                        e.message ?: "Failed to start recognition",
                    )
                }
            }
        }

        return handle
    }

    suspend fun validateDictionary(dictText: String): DictionaryStatsDto =
        withContext(asrDispatcher) {
            nativeBridge.validateDictionary(dictText)
        }

    suspend fun listHistory(limit: Int = 500): List<HistoryEntryDto> =
        withContext(asrDispatcher) {
            val file = settingsStore.historyFile
            if (!file.isFile) {
                emptyList()
            } else {
                nativeBridge.historyList(file.absolutePath, limit)
            }
        }

    suspend fun clearHistory() = withContext(asrDispatcher) {
        val file = settingsStore.historyFile
        if (file.isFile) {
            file.writeText("", Charsets.UTF_8)
        }
    }

    suspend fun scanSuggestions(dictText: String = settingsStore.readDictionaryText()): ScanSuggestionsDto =
        withContext(asrDispatcher) {
            val file = settingsStore.historyFile
            if (!file.isFile) {
                ScanSuggestionsDto()
            } else {
                nativeBridge.scanSuggestions(file.absolutePath, dictText)
            }
        }

    suspend fun evaluateTeachTakes(
        targetWord: String,
        take1Pcm16: ShortArray?,
        take2Pcm16: ShortArray?,
        take3Pcm16: ShortArray?,
    ): TeachEvaluateDto = withContext(asrDispatcher) {
        require(modelManager.areModelsReady()) { "Download speech models first" }
        idleUnloadJob?.cancel()
        val handle = ensureModelsLoadedLocked()
        val settings = settingsStore.settings.value
        val dictText = settingsStore.readDictionaryText()
        val result = nativeBridge.teachEvaluate(
            engineHandle = handle,
            targetWord = targetWord,
            dictText = dictText,
            hotwordScore = settings.hotwordScore,
            take1Pcm16 = take1Pcm16,
            take2Pcm16 = take2Pcm16,
            take3Pcm16 = take3Pcm16,
        )
        scheduleIdleUnload()
        result
    }

    fun unloadModelsNow() {
        scope.launch {
            if (activeSessionHandle != 0L) return@launch
            unloadModelsLocked()
        }
    }

    fun onTrimMemory(level: Int) {
        if (level >= ComponentCallbacks2.TRIM_MEMORY_BACKGROUND) {
            unloadModelsNow()
        }
    }

    private fun ensureModelsLoadedLocked(): Long {
        if (engineHandle != 0L) return engineHandle
        val threads = Runtime.getRuntime().availableProcessors().coerceIn(2, 4)
        val handle = nativeBridge.loadModels(
            asrPath = modelManager.asrModelFile.absolutePath,
            vadPath = modelManager.vadModelFile.absolutePath,
            threads = threads,
        )
        engineHandle = handle
        _isModelLoaded.value = true
        return handle
    }

    private fun unloadModelsLocked() {
        val handle = engineHandle
        engineHandle = 0L
        _isModelLoaded.value = false
        if (handle != 0L) {
            runCatching { nativeBridge.unloadModels(handle) }
        }
    }

    private fun scheduleIdleUnload() {
        idleUnloadJob?.cancel()
        idleUnloadJob = scope.launch {
            delay(IDLE_UNLOAD_DELAY_MS)
            if (activeSessionHandle == 0L) {
                unloadModelsLocked()
            }
        }
    }

    private fun scheduleAutoFixDismiss() {
        autoFixDismissJob?.cancel()
        autoFixDismissJob = scope.launch {
            delay(AUTO_FIX_CHIP_TIMEOUT_MS)
            if (_pillState.value is PillState.AutoFixChip) {
                resetToResting()
            }
        }
    }

    private suspend fun deliverText(cleanText: String): InsertionOutcome {
        val sink = scratchpadSink
        if (sink != null) {
            mainHandler.post { sink(cleanText) }
            return InsertionOutcome(inserted = true, insertedText = cleanText)
        }

        val service = TinyQuillAccessibilityService.activeInstance
        if (service != null) {
            val settings = settingsStore.settings.value
            return withContext(Dispatchers.Main.immediate) {
                service.injectText(cleanText, settings)
            }
        }

        copyToClipboardAndToast(cleanText)
        return InsertionOutcome(inserted = false, insertedText = cleanText)
    }

    private fun copyToClipboardAndToast(text: String) {
        mainHandler.post {
            val clipboard = context.getSystemService(ClipboardManager::class.java)
            clipboard?.setPrimaryClip(ClipData.newPlainText("TinyQuill", text))
            Toast.makeText(
                context,
                context.getString(R.string.toast_copied_fallback),
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    private fun failActiveSessionLocked(message: String) {
        micRecorder.stop()
        DictationForegroundService.stop(context)
        val session = activeSessionHandle
        activeSessionHandle = 0L
        if (session != 0L) {
            runCatching { nativeBridge.sessionCancel(session) }
        }
        scratchpadSink = null
        showTransientError(message)
    }

    private fun showTransientError(message: String) {
        _pillState.value = PillState.Error(message)
        scope.launch {
            delay(2_500L)
            if (_pillState.value is PillState.Error) {
                resetToResting()
            }
        }
    }

    private fun resetToResting() {
        val settings = settingsStore.settings.value
        _pillState.value = PillStateMachine.onDismissToResting(
            hasEditableFocus = hasEditableFocus,
            isSensitiveField = isSensitiveField,
            alwaysShowEdgeTab = settings.alwaysShowEdgeTab,
            dismissedForCurrentField = dismissedForCurrentField,
        )
    }

    private fun vibrateTick(durationMs: Long) {
        if (!settingsStore.settings.value.hapticsEnabled) return
        val vibrator: Vibrator? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            context.getSystemService(VibratorManager::class.java)?.defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            context.getSystemService(Vibrator::class.java)
        }
        if (vibrator?.hasVibrator() == true) {
            runCatching {
                vibrator.vibrate(
                    VibrationEffect.createOneShot(durationMs, VibrationEffect.DEFAULT_AMPLITUDE),
                )
            }
        }
    }

    companion object {
        private const val IDLE_UNLOAD_DELAY_MS = 5 * 60 * 1000L
        private const val AUTO_FIX_CHIP_TIMEOUT_MS = 4_000L
    }
}
