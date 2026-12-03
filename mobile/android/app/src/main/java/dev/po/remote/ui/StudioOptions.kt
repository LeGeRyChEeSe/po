package dev.po.remote.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R

/**
 * One setting of a generation: the workflow's own value first, values proposed, the user's own
 * values (kept on the phone, each with a small cross to forget it), and "+" to enter any value.
 * `null` chosen: the workflow's own.
 */
@Composable
internal fun OptionRow(
    state: AppState,
    key: String,
    label: String,
    own: String?,
    presets: List<String>,
    chosen: String?,
    hint: String,
    numeric: Boolean = true,
    valid: (String) -> Boolean = { it.isNotBlank() },
    shown: (String) -> String = { it },
    ownLabel: String? = null,
    onChoose: (String?) -> Unit,
) {
    var entering by remember { mutableStateOf(false) }
    val mine = state.customValues(key)
    Column(Modifier.fillMaxWidth().padding(top = 6.dp)) {
        Text(label, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Row(Modifier.padding(top = 6.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            ActionPill(ownLabel ?: stringResource(R.string.st_own, own ?: "-"), on = chosen == null) { onChoose(null) }
            presets.filter { it != own }.forEach { v -> ActionPill(shown(v), on = chosen == v) { onChoose(v) } }
            mine.filter { it !in presets }.forEach { v ->
                CustomPill(shown(v), on = chosen == v, onClick = { onChoose(v) }) {
                    state.removeCustomValue(key, v)
                    if (chosen == v) onChoose(null)
                }
            }
            ActionPill("+") { entering = true }
        }
    }
    if (entering) {
        var text by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { entering = false },
            title = { Text(label) },
            text = {
                OutlinedTextField(
                    text, { text = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), placeholder = { Text(hint) },
                    isError = text.isNotBlank() && !valid(text.trim()),
                    keyboardOptions = KeyboardOptions(keyboardType = if (numeric) KeyboardType.Decimal else KeyboardType.Text),
                )
            },
            confirmButton = {
                TextButton(enabled = valid(text.trim()), onClick = {
                    val v = text.trim().replace(',', '.')
                    state.addCustomValue(key, v)
                    onChoose(v)
                    entering = false
                }) { Text(stringResource(R.string.ri_save)) }
            },
            dismissButton = { TextButton(onClick = { entering = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

/** A value the user entered: chosen with a touch, forgotten with its cross. */
@Composable
private fun CustomPill(text: String, on: Boolean, onClick: () -> Unit, onForget: () -> Unit) {
    val tint = MaterialTheme.colorScheme.primary
    val edge = if (on) tint else MaterialTheme.colorScheme.outlineVariant
    Row(
        Modifier.clip(RoundedCornerShape(14.dp)).border(1.dp, edge, RoundedCornerShape(14.dp))
            .background(if (on) tint.copy(alpha = 0.12f) else MaterialTheme.colorScheme.surface),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1,
            color = if (on) tint else MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.clickable(onClick = onClick).padding(start = 12.dp, end = 6.dp, top = 7.dp, bottom = 7.dp),
        )
        Text("×", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.clickable(onClick = onForget).padding(start = 2.dp, end = 10.dp, top = 5.dp, bottom = 5.dp))
    }
}
