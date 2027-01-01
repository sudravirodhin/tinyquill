package com.sudravirodhin.tinyquill.overlay

import com.sudravirodhin.tinyquill.nativebridge.AutoFixDto

sealed interface PillState {
    data object Hidden : PillState
    data object EdgeTab : PillState
    data object Idle : PillState
    data object LoadingModel : PillState
    data class Listening(
        val preview: String = "",
        val rms: Float = 0f,
    ) : PillState

    data object Finalizing : PillState
    data class AutoFixChip(
        val autoFix: AutoFixDto,
        val previousText: String?,
        val insertedText: String,
    ) : PillState

    data class Error(val message: String) : PillState
}

/**
 * Pure, unit-testable state machine governing the floating pill lifecycle.
 */
object PillStateMachine {
    fun restingState(
        hasEditableFocus: Boolean,
        isSensitiveField: Boolean,
        alwaysShowEdgeTab: Boolean,
        dismissedForCurrentField: Boolean = false,
    ): PillState = when {
        isSensitiveField -> PillState.Hidden
        dismissedForCurrentField -> PillState.Hidden
        hasEditableFocus -> PillState.Idle
        alwaysShowEdgeTab -> PillState.EdgeTab
        else -> PillState.Hidden
    }

    fun onFocusChanged(
        current: PillState,
        hasEditableFocus: Boolean,
        isSensitiveField: Boolean,
        alwaysShowEdgeTab: Boolean,
        dismissedForCurrentField: Boolean = false,
    ): PillState {
        if (isSensitiveField) {
            return PillState.Hidden
        }
        return when (current) {
            is PillState.Listening,
            is PillState.LoadingModel,
            is PillState.Finalizing,
            -> current // Don't drop an active recording when focus transiently shifts
            is PillState.AutoFixChip -> current
            else -> restingState(
                hasEditableFocus = hasEditableFocus,
                isSensitiveField = false,
                alwaysShowEdgeTab = alwaysShowEdgeTab,
                dismissedForCurrentField = dismissedForCurrentField,
            )
        }
    }

    fun onStartRequested(current: PillState, modelLoaded: Boolean): PillState = when (current) {
        is PillState.Listening, is PillState.LoadingModel, is PillState.Finalizing -> current
        else -> if (modelLoaded) PillState.Listening() else PillState.LoadingModel
    }

    fun onModelLoaded(current: PillState): PillState =
        if (current is PillState.LoadingModel) PillState.Listening() else current

    fun onPreviewUpdate(current: PillState, preview: String, rms: Float): PillState =
        if (current is PillState.Listening) {
            current.copy(preview = preview, rms = rms)
        } else {
            current
        }

    fun onStopRequested(current: PillState): PillState =
        if (current is PillState.Listening) PillState.Finalizing else current

    fun onFinished(
        autoFixes: List<AutoFixDto>,
        previousText: String?,
        insertedText: String,
        hasEditableFocus: Boolean,
        isSensitiveField: Boolean,
        alwaysShowEdgeTab: Boolean,
        dismissedForCurrentField: Boolean = false,
    ): PillState {
        val firstFix = autoFixes.firstOrNull()
        return if (firstFix != null && !isSensitiveField) {
            PillState.AutoFixChip(
                autoFix = firstFix,
                previousText = previousText,
                insertedText = insertedText,
            )
        } else {
            restingState(
                hasEditableFocus = hasEditableFocus,
                isSensitiveField = isSensitiveField,
                alwaysShowEdgeTab = alwaysShowEdgeTab,
                dismissedForCurrentField = dismissedForCurrentField,
            )
        }
    }

    fun onDismissToResting(
        hasEditableFocus: Boolean,
        isSensitiveField: Boolean,
        alwaysShowEdgeTab: Boolean,
        dismissedForCurrentField: Boolean = false,
    ): PillState = restingState(
        hasEditableFocus = hasEditableFocus,
        isSensitiveField = isSensitiveField,
        alwaysShowEdgeTab = alwaysShowEdgeTab,
        dismissedForCurrentField = dismissedForCurrentField,
    )
}
