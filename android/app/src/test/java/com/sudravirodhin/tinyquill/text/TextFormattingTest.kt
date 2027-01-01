package com.sudravirodhin.tinyquill.text

import org.junit.Assert.assertEquals
import org.junit.Test

class TextFormattingTest {
    @Test
    fun spliceAtEndAddsLeadingSpaceAfterWord() {
        val result = TextFormatting.spliceAtCursor(
            existingText = "Hello",
            selStart = 5,
            selEnd = 5,
            dictatedText = "world.",
            autoLeadingSpace = true,
            trailingSpace = false,
        )
        assertEquals("Hello world.", result.newText)
        assertEquals(" world.", result.insertedText)
        assertEquals(12, result.newCursorPos)
    }

    @Test
    fun spliceDoesNotDoubleSpaceAfterExistingSpace() {
        val result = TextFormatting.spliceAtCursor(
            existingText = "Hello ",
            selStart = 6,
            selEnd = 6,
            dictatedText = "world.",
            autoLeadingSpace = true,
            trailingSpace = false,
        )
        assertEquals("Hello world.", result.newText)
        assertEquals("world.", result.insertedText)
        assertEquals(12, result.newCursorPos)
    }

    @Test
    fun spliceDoesNotAddLeadingSpaceBeforePunctuation() {
        val result = TextFormatting.spliceAtCursor(
            existingText = "Hello",
            selStart = 5,
            selEnd = 5,
            dictatedText = ", world!",
            autoLeadingSpace = true,
            trailingSpace = false,
        )
        assertEquals("Hello, world!", result.newText)
        assertEquals(", world!", result.insertedText)
    }

    @Test
    fun spliceReplacesSelectedRangeAndAddsTrailingSpaceWhenEnabled() {
        val result = TextFormatting.spliceAtCursor(
            existingText = "The quick brown fox",
            selStart = 4,
            selEnd = 9,
            dictatedText = "lazy",
            autoLeadingSpace = true,
            trailingSpace = true,
        )
        assertEquals("The lazy brown fox", result.newText)
        assertEquals("lazy", result.insertedText)
        assertEquals(8, result.newCursorPos)
    }

    @Test
    fun spliceAddsTrailingSpaceWhenNextCharIsNotWhitespace() {
        val result = TextFormatting.spliceAtCursor(
            existingText = "Hello",
            selStart = 5,
            selEnd = 5,
            dictatedText = "world",
            autoLeadingSpace = true,
            trailingSpace = true,
        )
        assertEquals("Hello world ", result.newText)
        assertEquals(" world ", result.insertedText)
        assertEquals(12, result.newCursorPos)
    }

    @Test
    fun spliceHandlesInvalidNegativeCursorByAppending() {
        val result = TextFormatting.spliceAtCursor(
            existingText = "Note:",
            selStart = -1,
            selEnd = -1,
            dictatedText = "buy milk",
            autoLeadingSpace = true,
            trailingSpace = false,
        )
        assertEquals("Note: buy milk", result.newText)
        assertEquals(14, result.newCursorPos)
    }

    @Test
    fun trailingPreviewKeepsShortTextAndTruncatesLongTextFromStart() {
        assertEquals("short text", TextFormatting.formatTrailingPreview("  short   text "))
        val longText = "this is a much longer dictated sentence that exceeds the compact pill width"
        val preview = TextFormatting.formatTrailingPreview(longText, maxChars = 32)
        assert(preview.startsWith("… "))
        assert(preview.endsWith("pill width"))
    }
}
