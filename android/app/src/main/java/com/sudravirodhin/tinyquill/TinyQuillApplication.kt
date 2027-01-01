package com.sudravirodhin.tinyquill

import android.app.Application
import com.sudravirodhin.tinyquill.engine.DictationController
import com.sudravirodhin.tinyquill.models.ModelManager
import com.sudravirodhin.tinyquill.settings.SettingsStore
import java.io.File

class TinyQuillApplication : Application() {
    lateinit var settingsStore: SettingsStore
        private set

    lateinit var modelManager: ModelManager
        private set

    lateinit var dictationController: DictationController
        private set

    override fun onCreate() {
        super.onCreate()
        settingsStore = SettingsStore(this)
        modelManager = ModelManager(File(filesDir, "models"))
        dictationController = DictationController(
            context = this,
            modelManager = modelManager,
            settingsStore = settingsStore,
        )
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (::dictationController.isInitialized) {
            dictationController.onTrimMemory(level)
        }
    }
}
