package com.sudravirodhin.tinyquill.service

import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import android.speech.RecognitionService
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import com.sudravirodhin.tinyquill.TinyQuillApplication
import com.sudravirodhin.tinyquill.engine.ExternalRecognitionCallbacks
import com.sudravirodhin.tinyquill.engine.ExternalRecognitionHandle
import com.sudravirodhin.tinyquill.speech.SilenceConfig
import com.sudravirodhin.tinyquill.speech.SilenceDecision
import com.sudravirodhin.tinyquill.speech.SilenceDetector
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Exposes TinyQuill's 100% offline TinyASR engine as a standard Android
 * RecognitionService so third-party keyboards (e.g., HeliBoard, FlorisBoard)
 * and SpeechRecognizer clients can invoke it directly.
 */
class TinyQuillRecognitionService : RecognitionService() {
    @Volatile
    private var activeHandle: ExternalRecognitionHandle? = null

    override fun onStartListening(recognizerIntent: Intent?, listener: Callback?) {
        if (listener == null) return
        val app = application as TinyQuillApplication
        val wantsPartials = recognizerIntent?.getBooleanExtra(
            RecognizerIntent.EXTRA_PARTIAL_RESULTS,
            false,
        ) ?: false

        val completeSilence = recognizerIntent?.getLongExtra(
            RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS,
            -1L,
        )?.takeIf { it > 0L }
        val possiblyCompleteSilence = recognizerIntent?.getLongExtra(
            RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS,
            -1L,
        )?.takeIf { it > 0L }
        val minLength = recognizerIntent?.getLongExtra(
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

        var createdHandle: ExternalRecognitionHandle? = null
        createdHandle = app.dictationController.startExternalRecognition(
            ExternalRecognitionCallbacks(
                onReady = {
                    runCatching { listener.readyForSpeech(Bundle.EMPTY) }
                },
                onChunk = { rms, preview ->
                    if (stopping.get()) return@ExternalRecognitionCallbacks
                    runCatching { listener.rmsChanged(SilenceDetector.rmsToAndroidDb(rms)) }

                    val previewChanged = !preview.isNullOrBlank()
                    if (wantsPartials && previewChanged) {
                        val partialBundle = Bundle().apply {
                            putStringArrayList(
                                SpeechRecognizer.RESULTS_RECOGNITION,
                                arrayListOf(preview!!),
                            )
                        }
                        runCatching { listener.partialResults(partialBundle) }
                    }

                    when (
                        detector.onChunk(
                            nowMs = SystemClock.elapsedRealtime(),
                            rms = rms,
                            previewChanged = previewChanged,
                        )
                    ) {
                        SilenceDecision.SPEECH_STARTED -> {
                            runCatching { listener.beginningOfSpeech() }
                        }
                        SilenceDecision.END_OF_SPEECH -> {
                            if (stopping.compareAndSet(false, true)) {
                                runCatching { listener.endOfSpeech() }
                                createdHandle?.stop()
                            }
                        }
                        SilenceDecision.INITIAL_SILENCE_TIMEOUT -> {
                            if (stopping.compareAndSet(false, true)) {
                                createdHandle?.cancel()
                                activeHandle = null
                                runCatching { listener.error(SpeechRecognizer.ERROR_SPEECH_TIMEOUT) }
                            }
                        }
                        SilenceDecision.CONTINUE -> Unit
                    }
                },
                onFinalResult = { text ->
                    activeHandle = null
                    if (text.isBlank()) {
                        runCatching { listener.error(SpeechRecognizer.ERROR_NO_MATCH) }
                    } else {
                        val bundle = Bundle().apply {
                            putStringArrayList(
                                SpeechRecognizer.RESULTS_RECOGNITION,
                                arrayListOf(text),
                            )
                            putFloatArray(
                                SpeechRecognizer.CONFIDENCE_SCORES,
                                floatArrayOf(1.0f),
                            )
                        }
                        runCatching { listener.results(bundle) }
                    }
                },
                onError = { code, _ ->
                    activeHandle = null
                    runCatching { listener.error(code) }
                },
            ),
        )
        activeHandle = createdHandle
    }

    override fun onStopListening(listener: Callback?) {
        val handle = activeHandle
        activeHandle = null
        if (handle != null) {
            if (listener != null) {
                runCatching { listener.endOfSpeech() }
            }
            handle.stop()
        }
    }

    override fun onCancel(listener: Callback?) {
        val handle = activeHandle
        activeHandle = null
        handle?.cancel()
    }

    override fun onDestroy() {
        activeHandle?.cancel()
        activeHandle = null
        super.onDestroy()
    }
}
