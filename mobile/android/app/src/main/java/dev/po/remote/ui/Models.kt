package dev.po.remote.ui

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.LoadProgressRec
import uniffi.po_mobile.LoadedModelRec
import uniffi.po_mobile.ModelChoiceRec

/** "131072" is "131k", "262144" is "262k". */
internal fun contextText(tokens: UInt): String = when {
    tokens == 0u -> ""
    tokens >= 1_000_000u -> "${tokens.toLong() / 1_000_000}M"
    else -> "${tokens.toLong() / 1000}k"
}

/** "72326" MiB is "70.6 GB"; under a gigabyte, in MB. */
internal fun sizeText(mib: ULong): String = if (mib >= 1024u) "%.1f GB".format(mib.toLong() / 1024f) else "$mib MB"

/** One fact about a model, in a small pill that never cuts its text. */
@Composable
private fun Fact(text: String, color: Color = MaterialTheme.colorScheme.onSurfaceVariant, mono: Boolean = false, bold: Boolean = false) {
    Text(
        text,
        Modifier.clip(RoundedCornerShape(8.dp)).background(color.copy(alpha = 0.12f)).padding(horizontal = 8.dp, vertical = 3.dp),
        fontSize = 12.sp, color = color, fontFamily = if (mono) FontFamily.Monospace else null,
        fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal,
    )
}

/**
 * Everything about a model the choice depends on, wrapped on as many lines as it takes: its
 * engine, its quantization, who made it, its size, its context. Nothing is ever cut.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ModelFacts(engine: String, quant: String?, origin: String?, params: String?, context: UInt, sizeMib: ULong?, variant: String?) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(
            Modifier.clip(RoundedCornerShape(8.dp)).background(engineColor(engine).copy(alpha = 0.16f)).padding(horizontal = 8.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.size(7.dp).clip(CircleShape).background(engineColor(engine)))
            Spacer(Modifier.width(5.dp))
            Text(engineName(engine), fontSize = 12.sp, color = engineColor(engine), fontWeight = FontWeight.SemiBold)
        }
        quant?.let { Fact(it, MaterialTheme.colorScheme.primary, mono = true, bold = true) }
        variant?.split(" · ")?.forEach { Fact(it) }
        origin?.let { Fact(stringResource(R.string.md_by, it)) }
        params?.let { Fact(stringResource(R.string.md_params, it)) }
        if (context > 0u) Fact(stringResource(R.string.md_context, contextText(context)))
        sizeMib?.takeIf { it > 0u }?.let { Fact(sizeText(it)) }
    }
}

/** A model the PC can start, as the choice shows it: its whole name, then its facts. */
@Composable
internal fun ModelChoiceCard(m: ModelChoiceRec, onClick: () -> Unit) {
    val edge = when {
        m.loaded -> LocalPo.current.ok
        m.default -> MaterialTheme.colorScheme.primary
        else -> engineColor(m.engine)
    }
    CutCard(edge, onClick = onClick) {
        Row(verticalAlignment = Alignment.Top) {
            Text(m.label, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            if (m.loaded) Text(stringResource(R.string.md_loaded), fontSize = 12.sp, color = LocalPo.current.ok, fontWeight = FontWeight.SemiBold)
            else if (m.default) Text(stringResource(R.string.md_default), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold)
        }
        ModelFacts(m.engine, m.quant, m.origin, m.params, m.context, m.sizeMib, m.variant)
        if (m.fits == false) Text(stringResource(R.string.md_too_big), fontSize = 12.sp, color = LocalPo.current.warn)
    }
}

/**
 * The choice of a model: every model of the PC, all engines together, described in full. [onPick]
 * gets the one touched (a session switches to it, the cockpit loads it).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ModelsSheet(state: AppState, pc: String, title: String, onPick: (ModelChoiceRec) -> Unit, onClose: () -> Unit) {
    LaunchedEffect(pc) { state.loadModelChoices(pc) }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 16.dp)) {
            Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(start = 4.dp, bottom = 12.dp))
            val list = state.modelChoices
            if (list == null) {
                Box(Modifier.fillMaxWidth().height(160.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp) }
            } else {
                LazyColumn(Modifier.heightIn(max = 620.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    items(list, key = { it.id }) { m -> ModelChoiceCard(m) { onPick(m) } }
                    item { Spacer(Modifier.height(16.dp)) }
                }
            }
        }
    }
}

/** A model in memory on the PC: its whole name, its facts, whether it works now. */
@Composable
internal fun LoadedModelLine(m: LoadedModelRec) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (m.busy) LiveDot(MaterialTheme.colorScheme.primary, 10.dp) else Box(Modifier.size(10.dp).clip(CircleShape).background(LocalPo.current.ok))
            Spacer(Modifier.width(10.dp))
            Text(m.label.ifBlank { m.id }, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        }
        Text(
            stringResource(if (m.busy) R.string.md_working else R.string.md_ready) + " · " + stringResource(R.string.md_port, m.port.toInt()),
            fontSize = 12.sp, color = if (m.busy) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        ModelFacts(m.engine, m.quant, null, null, m.context, null, null)
    }
}

/** "65" seconds is "1:05". */
private fun clock(ms: Long): String {
    val s = (ms / 1000).coerceAtLeast(0)
    return "%d:%02d".format(s / 60, s % 60)
}

/**
 * A model loading: a ring that fills with the real time against the time it took last time (or
 * turns on itself when Po does not know), the engine's own stage, and the clock.
 */
@Composable
internal fun LoadingRing(load: LoadProgressRec) {
    val expected = load.expectedMs?.toLong()
    val elapsed = load.elapsedMs.toLong()
    val target = if (expected != null && expected > 0) (elapsed.toFloat() / expected).coerceIn(0f, 0.97f) else null
    val shown by animateFloatAsState(target ?: 0f, tween(900, easing = LinearEasing), label = "load")
    val spin by rememberInfiniteTransition(label = "spin").animateFloat(0f, 360f, infiniteRepeatable(tween(1600, easing = LinearEasing), RepeatMode.Restart), label = "a")
    val color = MaterialTheme.colorScheme.primary
    val track = MaterialTheme.colorScheme.surfaceContainerHighest
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(contentAlignment = Alignment.Center) {
            Canvas(Modifier.size(64.dp)) {
                val stroke = 6.dp.toPx()
                val inset = stroke / 2
                val box = Size(size.width - stroke, size.height - stroke)
                drawArc(track, 0f, 360f, false, Offset(inset, inset), box, style = Stroke(stroke))
                if (target != null) drawArc(color, -90f, 360f * shown, false, Offset(inset, inset), box, style = Stroke(stroke, cap = StrokeCap.Round))
                else drawArc(color, spin - 90f, 70f, false, Offset(inset, inset), box, style = Stroke(stroke, cap = StrokeCap.Round))
            }
            Text(clock(elapsed), fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        }
        Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f)) {
            Text(load.label.ifBlank { load.model }, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            if (load.stage.isNotBlank()) Text(load.stage, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (expected != null && expected > elapsed) {
                Text(stringResource(R.string.md_left, clock(expected - elapsed)), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary)
            }
        }
    }
}

/**
 * The cockpit's model card: the model at work with its facts and a way to change it; a load under
 * way with its ring; or nothing in memory and the default model one touch away.
 */
@Composable
internal fun CockpitModelCard(state: AppState, pc: String) {
    var choosing by remember { mutableStateOf(false) }
    // The models are asked once: the start button then names the default one.
    LaunchedEffect(pc) { if (state.modelChoices == null) state.loadModelChoices(pc) }
    val usage = state.usage
    val load = usage?.load
    val loaded = usage?.models.orEmpty()
    val loading = load != null && !load.done && load.error == null
    CutCard(if (loading) MaterialTheme.colorScheme.primary else if (loaded.isNotEmpty()) LocalPo.current.ok else MaterialTheme.colorScheme.outline) {
        Overline(stringResource(R.string.md_model))
        when {
            loading -> LoadingRing(load!!)
            loaded.isNotEmpty() -> loaded.forEach { LoadedModelLine(it) }
            else -> {
                val label = state.defaultModelLabel
                Box(
                    Modifier.fillMaxWidth().padding(top = 4.dp).heightIn(min = 52.dp).clip(RoundedCornerShape(26.dp))
                        .background(MaterialTheme.colorScheme.primary).clickable { state.loadModel(pc, null) },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        if (label != null) stringResource(R.string.md_launch, label) else stringResource(R.string.md_launch_default),
                        color = MaterialTheme.colorScheme.onPrimary, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 18.dp, vertical = 12.dp),
                    )
                }
            }
        }
        load?.error?.let { Text(it, fontSize = 13.sp, color = MaterialTheme.colorScheme.error) }
        if (!loading) {
            Text(
                stringResource(R.string.md_change),
                Modifier.clip(RoundedCornerShape(10.dp)).border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(10.dp)).clickable { choosing = true }.padding(horizontal = 12.dp, vertical = 8.dp),
                fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
            )
        }
    }
    if (choosing) ModelsSheet(state, pc, stringResource(R.string.md_choose), onPick = { choosing = false; state.loadModel(pc, it.id) }) { choosing = false }
}
