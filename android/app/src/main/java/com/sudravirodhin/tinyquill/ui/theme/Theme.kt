package com.sudravirodhin.tinyquill.ui.theme

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext

private val FallbackDarkColorScheme = darkColorScheme(
    primary = Color(0xFF7CE7B6),
    onPrimary = Color(0xFF003824),
    secondary = Color(0xFFB5CCBF),
    tertiary = Color(0xFFA2CEDE),
    background = Color(0xFF101214),
    surface = Color(0xFF16191D),
)

private val FallbackLightColorScheme = lightColorScheme(
    primary = Color(0xFF006C49),
    onPrimary = Color(0xFFFFFFFF),
    secondary = Color(0xFF4D6357),
    tertiary = Color(0xFF3E6373),
)

@Composable
fun TinyQuillTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    dynamicColor: Boolean = true,
    content: @Composable () -> Unit,
) {
    val colorScheme = when {
        dynamicColor && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
            val context = LocalContext.current
            if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        }
        darkTheme -> FallbackDarkColorScheme
        else -> FallbackLightColorScheme
    }

    MaterialTheme(
        colorScheme = colorScheme,
        content = content,
    )
}
