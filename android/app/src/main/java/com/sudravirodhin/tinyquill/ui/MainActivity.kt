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
import androidx.compose.runtime.mutableStateOf
import androidx.core.content.ContextCompat
import com.sudravirodhin.tinyquill.TinyQuillApplication
import com.sudravirodhin.tinyquill.service.TinyQuillAccessibilityService
import com.sudravirodhin.tinyquill.ui.theme.TinyQuillTheme

data class PermissionSnapshot(
    val hasMic: Boolean = false,
    val hasOverlay: Boolean = false,
    val hasAccessibility: Boolean = false,
    val hasBatteryExemption: Boolean = false,
)

class MainActivity : ComponentActivity() {
    private val permissionSnapshot = mutableStateOf(PermissionSnapshot())

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) {
        refreshPermissions()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        refreshPermissions()

        val app = application as TinyQuillApplication

        setContent {
            TinyQuillTheme {
                HomeScreen(
                    modelManager = app.modelManager,
                    settingsStore = app.settingsStore,
                    dictationController = app.dictationController,
                    permissions = permissionSnapshot.value,
                    onRequestMicPermission = {
                        val perms = buildList {
                            add(Manifest.permission.RECORD_AUDIO)
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                add(Manifest.permission.POST_NOTIFICATIONS)
                            }
                        }
                        permissionLauncher.launch(perms.toTypedArray())
                    },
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
                                startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
                            }
                    },
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        refreshPermissions()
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
