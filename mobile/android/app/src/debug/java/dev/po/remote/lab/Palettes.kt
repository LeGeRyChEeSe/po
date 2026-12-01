package dev.po.remote.lab

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

/* The palettes of the concepts, dark and light (hex from their specs). */

fun inkBamboo(dark: Boolean) = if (dark) Palette(
    bg = Color(0xFF0F1216), surface = Color(0xFF171B21), surface2 = Color(0xFF1F252D), text = Color(0xFFEDF0F3), dim = Color(0xFFA2ACB8),
    faint = Color(0xFF6F7A87), accent = Color(0xFF5FD49B), onAccent = Color(0xFF06281A), accent2 = Color(0xFFB9A3FF), ok = Color(0xFF5FD49B),
    warn = Color(0xFFFFB84D), err = Color(0xFFFF7A7A), line = Color(0xFF2F3842), userBubble = Color(0xFF1E2B35), onUserBubble = Color(0xFFEDF0F3),
) else Palette(
    bg = Color(0xFFF6F4EE), surface = Color(0xFFFFFFFF), surface2 = Color(0xFFECE9E1), text = Color(0xFF16191D), dim = Color(0xFF59616C),
    faint = Color(0xFF8A919B), accent = Color(0xFF14794A), onAccent = Color(0xFFFFFFFF), accent2 = Color(0xFF5E44C9), ok = Color(0xFF14794A),
    warn = Color(0xFF8F5600), err = Color(0xFFB3261E), line = Color(0xFFD3CEC2), userBubble = Color(0xFFE2ECEF), onUserBubble = Color(0xFF16191D),
)

fun riceMatcha(dark: Boolean) = if (dark) Palette(
    bg = Color(0xFF111312), surface = Color(0xFF1F2321), surface2 = Color(0xFF252B27), text = Color(0xFFECEFEA), dim = Color(0xFFA6AEA8),
    faint = Color(0xFF737C75), accent = Color(0xFFA9CF6E), onAccent = Color(0xFF15200A), accent2 = Color(0xFFB4A6FF), ok = Color(0xFFA9CF6E),
    warn = Color(0xFFF3B94D), err = Color(0xFFF07B6E), line = Color(0xFF2C312E), userBubble = Color(0xFF232A24), onUserBubble = Color(0xFFECEFEA),
    radius = 22.dp,
) else Palette(
    bg = Color(0xFFF7F6F1), surface = Color(0xFFFFFFFF), surface2 = Color(0xFFEEEDE6), text = Color(0xFF1B1E1C), dim = Color(0xFF545C56),
    faint = Color(0xFF858C86), accent = Color(0xFF4A7A1C), onAccent = Color(0xFFFFFFFF), accent2 = Color(0xFF5A47D1), ok = Color(0xFF4A7A1C),
    warn = Color(0xFF8F5C00), err = Color(0xFFB8382B), line = Color(0xFFDEDCD3), userBubble = Color(0xFFE8EFDD), onUserBubble = Color(0xFF1B1E1C),
    radius = 22.dp,
)

fun nightFlight(dark: Boolean) = if (dark) Palette(
    bg = Color(0xFF0B0E13), surface = Color(0xFF141922), surface2 = Color(0xFF1B212C), text = Color(0xFFEEF1F6), dim = Color(0xFFA9B3C2),
    faint = Color(0xFF7A8598), accent = Color(0xFF4BE38B), onAccent = Color(0xFF04210F), accent2 = Color(0xFFA98BFF), ok = Color(0xFF4BE38B),
    warn = Color(0xFFFFB23E), err = Color(0xFFFF5C5C), line = Color(0xFF2C3544), userBubble = Color(0xFF242C39), onUserBubble = Color(0xFFEEF1F6),
    radius = 14.dp,
) else Palette(
    bg = Color(0xFFF3F1EC), surface = Color(0xFFFFFFFF), surface2 = Color(0xFFECE9E2), text = Color(0xFF14171C), dim = Color(0xFF4E5663),
    faint = Color(0xFF646C79), accent = Color(0xFF0B7F43), onAccent = Color(0xFFFFFFFF), accent2 = Color(0xFF6A45E0), ok = Color(0xFF0B7F43),
    warn = Color(0xFFA85A00), err = Color(0xFFC8302F), line = Color(0xFFDDD8CE), userBubble = Color(0xFFECE9E2), onUserBubble = Color(0xFF14171C),
    radius = 14.dp,
)

/** Concept C's helper colour (sky), used for the crew. */
fun sky(dark: Boolean) = if (dark) Color(0xFF56C2FF) else Color(0xFF0A6FB0)
