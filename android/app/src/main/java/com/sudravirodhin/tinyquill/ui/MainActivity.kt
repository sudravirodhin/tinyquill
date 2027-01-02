package com.sudravirodhin.tinyquill.ui

import android.Manifest
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import com.sudravirodhin.tinyquill.BuildConfig
import com.sudravirodhin.tinyquill.TinyQuillApplication
import com.sudravirodhin.tinyquill.service.TinyQuillAccessibilityService
import com.sudravirodhin.tinyquill.ui.theme.TinyQuillTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

data class PermissionSnapshot(
    val hasMic: Boolean = false,
    val hasOverlay: Boolean = false,
    val hasAccessibility: Boolean = false,
    val hasBatteryExemption: Boolean = false,
)

private enum class AppTab(val label: String, val icon: ImageVector) {
    HOME("Home", Icons.Default.Home),
    DICTIONARY("Dict", Icons.Default.Edit),
    TEACH("Teach", Icons.Default.PlayArrow),
    HISTORY("History", Icons.AutoMirrored.Filled.List),
    SETTINGS("Settings", Icons.Default.Settings),
}

class MainActivity : ComponentActivity() {
    private val permissionSnapshot = mutableStateOf(PermissionSnapshot())
    private val dictionaryRefreshToken = mutableIntStateOf(0)
    private val pendingSnackbarMessage = mutableStateOf<String?>(null)

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) {
        refreshPermissions()
    }

    private val linkSafLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri == null) return@registerForActivityResult
        val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        runCatching { contentResolver.takePersistableUriPermission(uri, flags) }
            .onFailure {
                runCatching {
                    contentResolver.takePersistableUriPermission(
                        uri,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                    )
                }
            }
        val app = application as TinyQuillApplication
        lifecycleScope.launch {
            val res = withContext(Dispatchers.IO) {
                app.settingsStore.linkSafDictionary(uri)
            }
            dictionaryRefreshToken.intValue++
            pendingSnackbarMessage.value = res.error
                ?: "Linked ${res.displayName ?: "dictionary.txt"}"
        }
    }

    private val importOnceLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri == null) return@registerForActivityResult
        val app = application as TinyQuillApplication
        lifecycleScope.launch {
            val ok = withContext(Dispatchers.IO) {
                val content = app.settingsStore.readTextFromSafUri(uri) ?: return@withContext false
                app.settingsStore.writeDictionaryText(content, syncToLinkedSaf = true)
                true
            }
            dictionaryRefreshToken.intValue++
            pendingSnackbarMessage.value = if (ok) {
                "Imported dictionary.txt"
            } else {
                "Could not read selected file"
            }
        }
    }

    private val exportOnceLauncher = registerForActivityResult(
        ActivityResultContracts.CreateDocument("text/plain"),
    ) { uri ->
        if (uri == null) return@registerForActivityResult
        val app = application as TinyQuillApplication
        lifecycleScope.launch {
            val ok = withContext(Dispatchers.IO) {
                val text = app.settingsStore.readDictionaryText()
                app.settingsStore.writeTextToSafUri(uri, text)
            }
            pendingSnackbarMessage.value = if (ok) {
                "Exported dictionary.txt"
            } else {
                "Export failed"
            }
        }
    }

    @OptIn(ExperimentalMaterial3Api::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        refreshPermissions()

        val app = application as TinyQuillApplication

        setContent {
            TinyQuillTheme {
                var currentTab by remember { mutableStateOf(AppTab.HOME) }
                val snackbarHostState = remember { SnackbarHostState() }
                val scope = rememberCoroutineScope()

                val showMessage: (String) -> Unit = { msg ->
                    scope.launch { snackbarHostState.showSnackbar(msg) }
                }

                val pending = pendingSnackbarMessage.value
                if (pending != null) {
                    pendingSnackbarMessage.value = null
                    showMessage(pending)
                }

                Scaffold(
                    topBar = {
                        TopAppBar(
                            title = {
                                Column {
                                    Text(
                                        text = when (currentTab) {
                                            AppTab.HOME -> "TinyQuill"
                                            AppTab.DICTIONARY -> "Dictionary"
                                            AppTab.TEACH -> "Teach Word"
                                            AppTab.HISTORY -> "History"
                                            AppTab.SETTINGS -> "Settings"
                                        },
                                        style = MaterialTheme.typography.titleLarge,
                                        fontWeight = FontWeight.SemiBold,
                                    )
                                    Text(
                                        text = "100% offline English dictation · v${BuildConfig.VERSION_NAME}",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            },
                        )
                    },
                    snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
                    bottomBar = {
                        NavigationBar {
                            AppTab.entries.forEach { tab ->
                                NavigationBarItem(
                                    selected = currentTab == tab,
                                    onClick = { currentTab = tab },
                                    icon = { Icon(tab.icon, contentDescription = tab.label) },
                                    label = { Text(tab.label) },
                                )
                            }
                        }
                    },
                ) { innerPadding ->
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
                    ) {
                        when (currentTab) {
                            AppTab.HOME -> HomeScreen(
                                modelManager = app.modelManager,
                                settingsStore = app.settingsStore,
                                dictationController = app.dictationController,
                                permissions = permissionSnapshot.value,
                                onRequestMicPermission = ::requestMicPermission,
                                onOpenOverlaySettings = {
                                    val intent = Intent(
                                        Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                                        Uri.parse("package:$packageName"),
                                    )
                                    startActivity(intent)
                                },
                                onOpenAccessibilitySettings = {
                                    startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
                                },
                                onOpenAppDetails = {
                                    val intent = Intent(
                                        Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                        Uri.parse("package:$packageName"),
                                    )
                                    startActivity(intent)
                                },
                                onRequestBatteryExemption = {
                                    val intent = Intent(
                                        Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                                        Uri.parse("package:$packageName"),
                                    )
                                    runCatching { startActivity(intent) }
                                        .onFailure {
                                            startActivity(
                                                Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS),
                                            )
                                        }
                                },
                            )

                            AppTab.DICTIONARY -> DictionaryScreen(
                                settingsStore = app.settingsStore,
                                dictationController = app.dictationController,
                                externalRefreshToken = dictionaryRefreshToken.intValue,
                                onLinkSafFile = { linkSafLauncher.launch(arrayOf("text/plain", "*/*")) },
                                onImportOnce = { importOnceLauncher.launch(arrayOf("text/plain", "*/*")) },
                                onExportOnce = { exportOnceLauncher.launch("dictionary.txt") },
                                onStatusMessage = showMessage,
                            )

                            AppTab.TEACH -> TeachWordScreen(
                                modelManager = app.modelManager,
                                settingsStore = app.settingsStore,
                                dictationController = app.dictationController,
                                hasMicPermission = permissionSnapshot.value.hasMic,
                                onRequestMicPermission = ::requestMicPermission,
                                onDictionaryUpdated = { dictionaryRefreshToken.intValue++ },
                                onStatusMessage = showMessage,
                            )

                            AppTab.HISTORY -> HistoryScreen(
                                dictationController = app.dictationController,
                                onNavigateToDictionary = { currentTab = AppTab.DICTIONARY },
                                onStatusMessage = showMessage,
                            )

                            AppTab.SETTINGS -> SettingsScreen(
                                modelManager = app.modelManager,
                                settingsStore = app.settingsStore,
                                dictationController = app.dictationController,
                                onStatusMessage = showMessage,
                            )
                        }
                    }
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        refreshPermissions()
        val app = application as TinyQuillApplication
        lifecycleScope.launch {
            val res = withContext(Dispatchers.IO) {
                app.settingsStore.syncFromLinkedSafIfNewer(force = false)
            }
            if (res.reloaded) {
                dictionaryRefreshToken.intValue++
            }
        }
    }

    private fun requestMicPermission() {
        val perms = buildList {
            add(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                add(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
        permissionLauncher.launch(perms.toTypedArray())
    }

    private fun refreshPermissions() {
        val hasMic = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.RECORD_AUDIO,
        ) == PackageManager.PERMISSION_GRANTED
        val hasOverlay = Settings.canDrawOverlays(this)
        val hasAccessibility = isAccessibilityServiceEnabled(this)
        val powerManager = getSystemService(PowerManager::class.java)
        val hasBattery = powerManager?.isIgnoringBatteryOptimizations(packageName) == true

        permissionSnapshot.value = PermissionSnapshot(
            hasMic = hasMic,
            hasOverlay = hasOverlay,
            hasAccessibility = hasAccessibility,
            hasBatteryExemption = hasBattery,
        )
    }

    private fun isAccessibilityServiceEnabled(context: Context): Boolean {
        if (TinyQuillAccessibilityService.activeInstance != null) return true
        val expected = ComponentName(context, TinyQuillAccessibilityService::class.java).flattenToString()
        val enabled = Settings.Secure.getString(
            context.contentResolver,
            Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
        ) ?: return false
        return enabled.split(':').any { it.equals(expected, ignoreCase = true) }
    }
}
