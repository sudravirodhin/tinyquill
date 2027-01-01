package com.sudravirodhin.tinyquill.service

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import androidx.core.content.ContextCompat

/**
 * Transparent no-animation trampoline Activity used only when Android 14–17 blocks
 * starting a microphone ForegroundService directly from a floating overlay.
 */
class MicTrampolineActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val intent = Intent(this, DictationForegroundService::class.java).apply {
            action = DictationForegroundService.ACTION_START
        }
        runCatching { ContextCompat.startForegroundService(this, intent) }
        finish()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }
}
