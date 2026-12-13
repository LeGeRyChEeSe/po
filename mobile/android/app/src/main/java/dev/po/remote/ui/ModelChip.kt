package dev.po.remote.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.InputRec
import uniffi.po_mobile.StatusRec

/** Each engine's colour, the same everywhere: the chip, the model list, the PC page. */
internal fun engineColor(engine: String): Color = when (engine.lowercase().replace(" ", "").replace("-", "")) {
    "strata" -> Color(0xFF3FB8A6)
    "llama.cpp", "llamacpp", "llamaserver" -> Color(0xFFE8974A)
    "ollama" -> Color(0xFF9AA7B4)
    "lmstudio" -> Color(0xFF6E8DF6)
    "vllm" -> Color(0xFFE5677F)
    "unslothstudio", "unsloth" -> Color(0xFF7BC86C)
    "" -> Color(0xFF8A8F98)
    else -> Color(0xFF58A9E8) // a cloud provider
}

/** How an engine is written for people. */
internal fun engineName(engine: String): String = when (engine.lowercase()) {
    "strata" -> "Strata"
    "llama.cpp" -> "llama.cpp"
    "ollama" -> "Ollama"
    "lmstudio", "lm studio" -> "LM Studio"
    "vllm" -> "vLLM"
    else -> engine.replaceFirstChar { it.uppercase() }
}

/** The way of working, on two axes: what the model may do, and whether it asks first. */
private enum class Style { Plan, Build, Auto }

private fun styleOf(mode: String) = when (mode) {
    "plan" -> Style.Plan
    "auto", "auto · bypass" -> Style.Auto
    else -> Style.Build
}

private fun asksOf(mode: String) = mode != "bypass" && mode != "auto · bypass"

private fun commandFor(style: Style, asks: Boolean) = when (style) {
    Style.Plan -> "/plan"
    Style.Build -> if (asks) "/builder" else "/bypass"
    Style.Auto -> if (asks) "/auto" else "/auto-bypass"
}

/**
 * The model chip, right of "+": the engine's dot, the model's name as people read it, and the way of
 * working only when it is not the usual one (plan, auto, no asking). One tap opens [ModelSheet].
 */
@Composable
internal fun ModelChip(state: AppState, status: StatusRec, modifier: Modifier = Modifier) {
    var open by remember { mutableStateOf(false) }
    // What answers, at a glance: the model starting or stopping (named), none at all (said, not
    // "Auto"), or the one in use.
    val activity = status.loading
    val none = activity == null && status.models.isEmpty() && status.model.isBlank()
    val label = when {
        activity != null && activity.model.isNotBlank() -> activity.model
        none -> stringResource(R.string.model_none)
        else -> status.modelLabel.ifBlank { status.model.ifBlank { stringResource(R.string.model_auto) } }
    }
    val style = styleOf(status.workMode)
    val asks = asksOf(status.workMode)
    Row(
        modifier.padding(start = 2.dp).heightIn(min = 40.dp).clip(RoundedCornerShape(20.dp)).clickable { open = true }.padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val loading = status.loading != null
        if (loading) CircularProgressIndicator(Modifier.size(10.dp), strokeWidth = 1.5.dp, color = engineColor(status.engine))
        else Box(Modifier.size(9.dp).clip(CircleShape).background(if (none) Tone.Todo.color() else engineColor(status.engine).copy(alpha = if (status.modelLoaded == false) 0.35f else 1f)))
        Spacer(Modifier.width(7.dp))
        Text(label, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        // A subagent at work on another model of the pack: said beside, the session's model stays named.
        if (activity == null && status.workingModels.isNotEmpty()) {
            Spacer(Modifier.width(6.dp))
            CircularProgressIndicator(Modifier.size(9.dp), strokeWidth = 1.5.dp, color = Tone.Running.color())
            Spacer(Modifier.width(4.dp))
            Text(
                stringResource(R.string.model_working_sub, status.workingModels.joinToString(", ")),
                style = MaterialTheme.typography.labelMedium, color = Tone.Running.color(),
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
            )
        }
        when {
            style == Style.Plan -> Tag(stringResource(R.string.mode_plan), Color(0xFF4F8EF7))
            style == Style.Auto -> Tag(stringResource(R.string.mode_auto), Color(0xFF9D7CD8))
        }
        // Acting without asking: one small red mark, so the model's name keeps its room.
        if (!asks) {
            Spacer(Modifier.width(6.dp))
            Icon(PoIcons.Bypass, stringResource(R.string.ms_no_ask), Modifier.size(14.dp), tint = MaterialTheme.colorScheme.error)
        }
        Icon(Icons.Default.KeyboardArrowDown, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (open) ModelSheet(state, status) { open = false }
}

/**
 * The model that will answer a saved conversation, before it is taken up again: the one starting on
 * the PC, else the one loaded (the conversation's own when it is), else none. Such a screen named
 * no model at all, though another had been started since.
 */
@Composable
internal fun SavedModelChip(state: AppState, modifier: Modifier = Modifier) {
    val (pc, key) = state.open ?: return
    LaunchedEffect(pc) { state.followCockpit(pc) }
    val usage = state.usage ?: return
    val own = state.allSessions.firstOrNull { it.savedId == key.removePrefix("saved:") }?.model
    val starting = usage.engines
    val answers = usage.models.firstOrNull { it.id == own } ?: usage.models.firstOrNull()
    val label = when {
        starting != null -> starting.model
        answers != null -> answers.label.ifBlank { answers.id }
        else -> stringResource(R.string.model_none)
    }
    // Below: what its start is doing, and the pack it was started for.
    val more = listOfNotNull(starting?.stage?.takeIf { it.isNotBlank() }, usage.packName?.takeIf { starting?.stopping != true && (starting != null || answers != null) }).joinToString(" · ")
    Row(modifier.padding(start = 12.dp).heightIn(min = 40.dp), verticalAlignment = Alignment.CenterVertically) {
        if (starting != null) CircularProgressIndicator(Modifier.size(10.dp), strokeWidth = 1.5.dp, color = Tone.Running.color())
        else Box(Modifier.size(9.dp).clip(CircleShape).background(answers?.let { engineColor(it.engine) } ?: Tone.Todo.color()))
        Spacer(Modifier.width(7.dp))
        Column {
            Text(label, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (more.isNotEmpty()) Text(more, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun Tag(text: String, color: Color) {
    Spacer(Modifier.width(6.dp))
    Text(text, fontSize = 11.sp, fontWeight = FontWeight.SemiBold, color = color, maxLines = 1)
}

/**
 * Everything about how the conversation is answered, in one sheet and in reading order: the model
 * in use (renamed with the pencil), how much it thinks, which model (all engines together, each with
 * its dot), and the way of working with "ask first".
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ModelSheet(state: AppState, status: StatusRec, onClose: () -> Unit) {
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var renaming by remember { mutableStateOf(false) }
    var details by remember { mutableStateOf(false) }
    var choosing by remember { mutableStateOf(false) }
    var tuning by remember { mutableStateOf(false) }
    val label = status.modelLabel.ifBlank { status.model }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = sheet) {
        Column(
            Modifier.navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            // 1. The model in use.
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(12.dp).clip(CircleShape).background(engineColor(status.engine)))
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(label.ifBlank { stringResource(R.string.model_auto) }, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    val loading = status.loading
                    Text(
                        listOfNotNull(
                            engineName(status.engine).takeIf { it.isNotBlank() },
                            when {
                                loading != null -> loading.stage.ifBlank { stringResource(R.string.loading_model) }
                                status.modelLoaded == false -> stringResource(R.string.model_not_in_memory)
                                else -> status.placement
                            },
                        ).joinToString(" · "),
                        fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (status.model.isNotBlank()) {
                    IconButton(onClick = { renaming = true }) { Icon(Icons.Default.Edit, stringResource(R.string.ms_rename), Modifier.size(20.dp)) }
                }
            }
            if (status.modelLoaded == false && status.loading == null) {
                Pill(stringResource(R.string.model_reload), MaterialTheme.colorScheme.primary, MaterialTheme.colorScheme.onPrimary) {
                    onClose()
                    state.send(InputRec.Command("/model load"))
                }
            }

            // 2. How much it thinks.
            Overline(stringResource(R.string.ms_thinking), modifier = Modifier.padding(top = 10.dp))
            val effort = status.effort?.lowercase() ?: "medium"
            Segments(
                listOf("off" to R.string.effort_off, "low" to R.string.effort_low, "medium" to R.string.effort_medium, "high" to R.string.effort_high).map { (key, res) ->
                    Triple(stringResource(res), effort == key || (key != "off" && effort.contains(key))) { state.send(InputRec.Setting("/effort $key")) }
                },
            )

            // 3. Which model: every model of the PC, all engines together, described in full.
            Overline(stringResource(R.string.ms_model), modifier = Modifier.padding(top = 10.dp))
            Text(
                stringResource(R.string.md_change),
                Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).clickable { choosing = true }.padding(16.dp),
                fontWeight = FontWeight.SemiBold,
            )

            // 4. The way of working, and whether it asks first.
            Overline(stringResource(R.string.ms_work), modifier = Modifier.padding(top = 10.dp))
            val style = styleOf(status.workMode)
            val asks = asksOf(status.workMode)
            Segments(
                listOf(
                    Triple(stringResource(R.string.mode_plan), style == Style.Plan) { state.send(InputRec.Setting(commandFor(Style.Plan, asks))) },
                    Triple(stringResource(R.string.mode_build), style == Style.Build) { state.send(InputRec.Setting(commandFor(Style.Build, asks))) },
                    Triple(stringResource(R.string.mode_auto), style == Style.Auto) { state.send(InputRec.Setting(commandFor(Style.Auto, asks))) },
                ),
            )
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).clickable(enabled = style != Style.Plan) { state.send(InputRec.Setting(commandFor(style, !asks))) }.padding(vertical = 6.dp, horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    stringResource(R.string.ms_ask), Modifier.weight(1f),
                    color = if (style == Style.Plan) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                )
                Switch(checked = asks || style == Style.Plan, enabled = style != Style.Plan, onCheckedChange = { state.send(InputRec.Setting(commandFor(style, it))) })
            }

            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                // A local model's own settings (context, reasoning, sampling...).
                // The engine, from the session or the PC's models (unknown while the model is not loaded).
                val engineOf = status.engine.ifBlank { state.modelChoices?.firstOrNull { it.id == status.model }?.engine ?: "" }
                if (status.model.isNotBlank() && (engineOf.isBlank() || engineOf.lowercase() in listOf("strata", "llama.cpp", "llama"))) {
                    TextButton(onClick = { tuning = true }) { Text(stringResource(R.string.mt_open)) }
                }
                TextButton(onClick = { details = true }) { Text(stringResource(R.string.ms_details)) }
            }
        }
    }
    if (renaming) RenameDialog(label, onClose = { renaming = false }) { name ->
        renaming = false
        state.send(InputRec.Setting(if (name == null) "/model name" else "/model name $name"))
    }
    if (details) ModelSheet(state, status.pinned, status.models) { details = false }
    state.open?.first?.let { pc -> if (tuning) ModelSettingsSheet(state, pc, status.model, label, status.engine.ifBlank { state.modelChoices?.firstOrNull { it.id == status.model }?.engine ?: "" }) { tuning = false } }
    val pc = state.open?.first
    if (choosing && pc != null) ModelsSheet(state, pc, stringResource(R.string.md_choose), onPack = { p ->
        choosing = false
        onClose()
        state.send(InputRec.Command("/model ${packPick(p.id)}"))
    }, onPick = {
        choosing = false
        onClose()
        state.send(InputRec.Command("/model ${it.id}"))
    }) { choosing = false }
}

@Composable
private fun ModelRow(name: String, engine: String?, current: Boolean, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 52.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        if (engine != null) Box(Modifier.size(9.dp).clip(CircleShape).background(engineColor(engine)))
        else Box(Modifier.size(9.dp).clip(CircleShape).border(1.5.dp, MaterialTheme.colorScheme.outline, CircleShape))
        Spacer(Modifier.width(12.dp))
        Text(name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = if (current) FontWeight.SemiBold else FontWeight.Normal)
        if (engine != null) Text(engineName(engine), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (current) {
            Spacer(Modifier.width(8.dp))
            Icon(Icons.Default.Check, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
        }
    }
}

/** A row of choices, one of them on. */
@Composable
internal fun Segments(choices: List<Triple<String, Boolean, () -> Unit>>) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).padding(4.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        choices.forEach { (text, on, pick) ->
            Box(
                Modifier.weight(1f).height(42.dp).clip(RoundedCornerShape(11.dp))
                    .background(if (on) MaterialTheme.colorScheme.primary else Color.Transparent)
                    .clickable(onClick = pick),
                contentAlignment = Alignment.Center,
            ) {
                Text(text, fontSize = 14.sp, maxLines = 1, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, color = if (on) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface)
            }
        }
    }
}

@Composable
private fun Pill(text: String, bg: Color, fg: Color, onClick: () -> Unit) {
    Box(Modifier.fillMaxWidth().height(46.dp).clip(RoundedCornerShape(23.dp)).background(bg).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        Text(text, color = fg, fontWeight = FontWeight.SemiBold)
    }
}

/** The user's own name for the model; "original name" gives back Po's. */
@Composable
private fun RenameDialog(current: String, onClose: () -> Unit, onDone: (String?) -> Unit) {
    var text by remember { mutableStateOf(current) }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(stringResource(R.string.ms_rename)) },
        text = { OutlinedTextField(text, { text = it }, singleLine = true, modifier = Modifier.fillMaxWidth()) },
        confirmButton = { TextButton(onClick = { onDone(text.trim().ifBlank { null }) }) { Text(stringResource(R.string.ok)) } },
        dismissButton = { TextButton(onClick = { onDone(null) }) { Text(stringResource(R.string.ms_reset_name)) } },
    )
}
