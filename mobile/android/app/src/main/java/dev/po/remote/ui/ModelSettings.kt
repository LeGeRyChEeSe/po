package dev.po.remote.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R

/**
 * A local model's own settings, kept on the PC: simple (its context, how much it thinks) or
 * advanced (its cache and sampling too), each with values proposed, the user's own, and "Po
 * decides"; the recommended settings clear them all, and Po chooses from the hardware.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ModelSettingsSheet(state: AppState, pc: String, model: String, label: String, engine: String, onClose: () -> Unit) {
    var values by remember(model) { mutableStateOf<Map<String, String?>?>(null) }
    var advanced by remember { mutableStateOf(false) }
    var clearing by remember { mutableStateOf(false) }
    val reload = { state.modelSettings(pc, model) { list -> values = list?.associate { it.key to it.value } ?: emptyMap() } }
    LaunchedEffect(model) { reload() }
    val set = { key: String, value: String? -> state.modelSettingSet(pc, model, key, value ?: "") { reload() } }
    val strata = engine.lowercase() == "strata"
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(
            Modifier.navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(stringResource(R.string.mt_title, label), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            Segments(
                listOf(
                    Triple(stringResource(R.string.mt_simple), !advanced) { advanced = false },
                    Triple(stringResource(R.string.mt_advanced), advanced) { advanced = true },
                ),
            )
            val v = values
            if (v == null) {
                Box(Modifier.fillMaxWidth().height(120.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp) }
                return@Column
            }
            val po = stringResource(R.string.mt_po)
            val number = { s: String -> s.replace(',', '.').toDoubleOrNull() != null }
            val k = { s: String -> s.toIntOrNull()?.let { if (it >= 1024 && it % 1024 == 0) "${it / 1024}k" else "$it" } ?: s }
            // Its name in the lists: the user's own, else its file's or config's.
            OptionRow(state, "model.name", stringResource(R.string.mt_name), null, emptyList(), v["name"], label,
                numeric = false, ownLabel = stringResource(R.string.mt_name_file)) { set("name", it) }
            OptionRow(state, "model.context", stringResource(R.string.mt_context), null, listOf("8192", "32768", "65536", "131072"), v["context"], "49152",
                valid = { s -> s.trim().lowercase().removeSuffix("k").toIntOrNull() != null }, shown = k, ownLabel = po) { set("context", it) }
            OptionRow(state, "model.reasoning", stringResource(R.string.mt_reasoning), null, listOf("off", "low", "medium", "high"), v["reasoning"], "auto",
                numeric = false, ownLabel = po) { set("reasoning", it) }
            if (advanced) {
                OptionRow(state, "model.cache", stringResource(R.string.mt_cache), null, if (strata) listOf("int8", "q4_0", "k8v4") else listOf("f16", "q8_0", "q4_0"), v["cache"], "q8_0",
                    numeric = false, ownLabel = po) { set("cache", it) }
                OptionRow(state, "model.temperature", stringResource(R.string.mt_temperature), null, listOf("0.2", "0.6", "0.8", "1"), v["temperature"], "0.7",
                    valid = number, ownLabel = po) { set("temperature", it) }
                OptionRow(state, "model.top_p", stringResource(R.string.mt_top_p), null, listOf("0.8", "0.9", "0.95"), v["top_p"], "0.85",
                    valid = number, ownLabel = po) { set("top_p", it) }
                OptionRow(state, "model.top_k", stringResource(R.string.mt_top_k), null, listOf("20", "40", "100"), v["top_k"], "64",
                    valid = { it.toIntOrNull() != null }, ownLabel = po) { set("top_k", it) }
                OptionRow(state, "model.min_p", stringResource(R.string.mt_min_p), null, listOf("0", "0.05", "0.1"), v["min_p"], "0.02",
                    valid = number, ownLabel = po) { set("min_p", it) }
                OptionRow(state, "model.repeat", stringResource(R.string.mt_repeat), null, listOf("1", "1.05", "1.1"), v["repeat_penalty"], "1.15",
                    valid = number, ownLabel = po) { set("repeat_penalty", it) }
                OptionRow(state, "model.max_output", stringResource(R.string.mt_max_output), null, listOf("2048", "8192", "32768"), v["max_output"], "16384",
                    valid = { it.toIntOrNull() != null }, shown = k, ownLabel = po) { set("max_output", it) }
                // Reading pictures (llama.cpp, the model's mmproj file): on its cards, on the
                // processor, or only the vision on one card (its number).
                if (!strata) OptionRow(state, "model.vision", stringResource(R.string.mt_vision), null, listOf("on", "cpu", "0", "1"), v["vision"], "1",
                    numeric = false, ownLabel = po) { set("vision", it) }
            }
            // Po looks for the best settings for this PC itself: placements, then engine settings.
            ActionPill(stringResource(R.string.op_open)) {
                onClose()
                state.go(dev.po.remote.Screen.Optimize(pc, model, label))
            }
            Text(stringResource(if (strata) R.string.op_open_hint_strata else R.string.op_open_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            // Everything back to Po's own choice, from the PC's hardware.
            val any = v.values.any { it != null }
            ActionPill(stringResource(R.string.mt_recommended), on = !any) { if (any) clearing = true }
            Text(stringResource(R.string.mt_recommended_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            // The user's own values are said before they are cleared: one touch must not lose them.
            if (clearing) {
                val own = v.filterValues { it != null }
                androidx.compose.material3.AlertDialog(
                    onDismissRequest = { clearing = false },
                    title = { Text(stringResource(R.string.mt_clear_title)) },
                    text = { Text(own.entries.joinToString("\n") { (key, value) -> "$key : $value" }) },
                    confirmButton = {
                        androidx.compose.material3.TextButton(onClick = {
                            clearing = false
                            own.keys.forEach { key -> set(key, null) }
                        }) { Text(stringResource(R.string.mt_clear)) }
                    },
                    dismissButton = { androidx.compose.material3.TextButton(onClick = { clearing = false }) { Text(stringResource(R.string.cancel)) } },
                )
            }
        }
    }
}
