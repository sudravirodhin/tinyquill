package com.sudravirodhin.tinyquill.overlay

import com.sudravirodhin.tinyquill.nativebridge.AutoFixDto
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PillStateMachineTest {
    @Test
    fun restingStateRespectsFocusSensitivityAndEdgeTab() {
        assertEquals(
            PillState.Hidden,
            PillStateMachine.restingState(
                hasEditableFocus = false,
                isSensitiveField = false,
                alwaysShowEdgeTab = false,
            ),
        )
        assertEquals(
            PillState.EdgeTab,
            PillStateMachine.restingState(
                hasEditableFocus = false,
                isSensitiveField = false,
                alwaysShowEdgeTab = true,
            ),
        )
        assertEquals(
            PillState.Idle,
            PillStateMachine.restingState(
                hasEditableFocus = true,
                isSensitiveField = false,
                alwaysShowEdgeTab = false,
            ),
        )
        assertEquals(
            PillState.Hidden,
            PillStateMachine.restingState(
                hasEditableFocus = true,
                isSensitiveField = true,
                alwaysShowEdgeTab = true,
            ),
        )
    }

    @Test
    fun activeListeningSurvivesTransientFocusLossButHidesOnSensitiveField() {
        val listening = PillState.Listening(preview = "testing", rms = 0.2f)
        val afterBlur = PillStateMachine.onFocusChanged(
            current = listening,
            hasEditableFocus = false,
            isSensitiveField = false,
            alwaysShowEdgeTab = false,
        )
        assertEquals(listening, afterBlur)

        val afterPassword = PillStateMachine.onFocusChanged(
            current = listening,
            hasEditableFocus = false,
            isSensitiveField = true,
            alwaysShowEdgeTab = true,
        )
        assertEquals(PillState.Hidden, afterPassword)
    }

    @Test
    fun finishShowsAutoFixChipOnlyWhenAutoFixFired() {
        val noFix = PillStateMachine.onFinished(
            autoFixes = emptyList(),
            previousText = "Hi",
            insertedText = " there",
            hasEditableFocus = true,
            isSensitiveField = false,
            alwaysShowEdgeTab = false,
        )
        assertEquals(PillState.Idle, noFix)

        val withFix = PillStateMachine.onFinished(
            autoFixes = listOf(AutoFixDto(heard = "tiny quill", replacedWith = "TinyQuill")),
            previousText = "Hi",
            insertedText = " TinyQuill",
            hasEditableFocus = true,
            isSensitiveField = false,
            alwaysShowEdgeTab = false,
        )
        assertTrue(withFix is PillState.AutoFixChip)
        val chip = withFix as PillState.AutoFixChip
        assertEquals("tiny quill", chip.autoFix.heard)
        assertEquals("TinyQuill", chip.autoFix.replacedWith)
    }

    @Test
    fun dismissedForCurrentFieldHidesUntilFocusChangesToNewField() {
        val dismissed = PillStateMachine.restingState(
            hasEditableFocus = true,
            isSensitiveField = false,
            alwaysShowEdgeTab = true,
            dismissedForCurrentField = true,
        )
        assertEquals(PillState.Hidden, dismissed)

        val reappeared = PillStateMachine.onFocusChanged(
            current = PillState.Hidden,
            hasEditableFocus = true,
            isSensitiveField = false,
            alwaysShowEdgeTab = false,
            dismissedForCurrentField = false,
        )
        assertEquals(PillState.Idle, reappeared)
    }
}
