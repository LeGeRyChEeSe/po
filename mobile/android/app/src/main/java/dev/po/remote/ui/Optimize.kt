package dev.po.remote.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import dev.po.remote.Screen
import kotlinx.coroutines.delay
import uniffi.po_mobile.OptimizeStepRec

/**
 * Optimizing a model's settings on the PC: first what to keep (its context, a quick or a full
 * search), said to be long for a big model; then, live, the setting being measured, those already
 * measured as bars, the best so far, the time left; at the end, the best kept in one touch.
 */
@Composable
fun OptimizeScreen(state: AppState, screen: Screen.Optimize) {
    val pc = screen.pc
    val o = state.optimizeFor(pc)
    // The optimization kept for this model on the PC (an earlier run, Po restarted since): shown
    // when none of its runs is in progress; "Start over" sets up a new one.
    var kept by remember(screen.model) { mutableStateOf<uniffi.po_mobile.OptimizeRec?>(null) }
    var fresh by remember(screen.model) { mutableStateOf(false) }
    // The run shown is this model's (another model's finished run is not this page's).
    val live = o?.takeIf { state.optimizeIsFor(pc, screen.model) }
    val mine = live ?: kept?.takeIf { !fresh }
    LaunchedEffect(pc) { state.loadOptimize(pc) }
    LaunchedEffect(pc, screen.model, live?.running) { state.optimizeSaved(pc, screen.model) { kept = it } }
    LaunchedEffect(mine?.running == true, pc) {
        while (state.optimizeFor(pc)?.running == true) {
            delay(1500)
            state.loadOptimize(pc)
            // The PC as the tries load it: its cards, its processor, its memory.
            state.refreshUsage(pc)
        }
    }
    BackHandler { state.back() }
    Ground {
        Box(Modifier.fillMaxSize()) {
            DotSky()
            Column(Modifier.fillMaxSize().statusBarsPadding()) {
                PageTop(stringResource(R.string.op_title), onBack = { state.back() })
                LazyColumn(
                    Modifier.fillMaxSize().navigationBarsPadding(),
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 32.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    item {
                        Text(if (mine != null && mine.model.isNotBlank()) mine.model else screen.label, fontSize = 20.sp, fontWeight = FontWeight.Bold)
                    }
                    if (mine == null || (!mine.running && mine.steps.isEmpty())) {
                        item { Setup(state, screen, mine?.error) }
                    } else {
                        item { Progress(state, pc, mine) { state.optimizeSaved(pc, screen.model) { kept = it } } }
                        if (mine.running) item { ResourcesCard(state.usage) }
                        // After an engine update: is the kept setting still right on the new version?
                        if (!mine.running && !mine.otherMachine && mine.bestLabel != null) item { EngineCard(state, pc, mine) { fresh = true; state.optimizeForget(pc) } }
                        val fastest = mine.steps.mapNotNull { it.writeTps }.maxOrNull() ?: 1.0
                        // Keyed by position: two steps may share a name (a setting measured again).
                        val n = mine.steps.size
                        itemsIndexed(mine.steps.reversed(), key = { i, _ -> n - 1 - i }) { _, step -> StepCard(step, fastest) }
                        if (!mine.running) item {
                            ActionPill(stringResource(R.string.op_again)) { state.optimizeForget(pc); fresh = true }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Setup(state: AppState, screen: Screen.Optimize, error: String?) {
    // 0: the context the model starts with (its settings', else its engine's).
    var context by remember { mutableStateOf(0u) }
    var full by remember { mutableStateOf(false) }
    var vision by remember { mutableStateOf(false) }
    val po = LocalPo.current
    CutCard(MaterialTheme.colorScheme.primary) {
        Text(stringResource(R.string.op_what), fontSize = 14.sp)
        Overline(stringResource(R.string.op_context), modifier = Modifier.padding(top = 6.dp))
        Segments(listOf(0u, 32768u, 65536u, 131072u).map { c -> Triple(if (c == 0u) stringResource(R.string.op_context_own) else "${c / 1024u}k", context == c) { context = c } })
        Overline(stringResource(R.string.op_depth), modifier = Modifier.padding(top = 6.dp))
        Segments(
            listOf(
                Triple(stringResource(R.string.op_quick), !full) { full = false },
                Triple(stringResource(R.string.op_full), full) { full = true },
            ),
        )
        Text(stringResource(if (full) R.string.op_full_hint else R.string.op_quick_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        // Pictures kept: every setting measured with them loaded, then where they run is tried.
        Overline(stringResource(R.string.op_vision), modifier = Modifier.padding(top = 6.dp))
        Segments(
            listOf(
                Triple(stringResource(R.string.op_vision_off), !vision) { vision = false },
                Triple(stringResource(R.string.op_vision_on), vision) { vision = true },
            ),
        )
        Text(stringResource(R.string.op_long_warning), fontSize = 12.sp, color = po.warn, modifier = Modifier.padding(top = 4.dp))
        if (error != null) Text(error, fontSize = 13.sp, color = MaterialTheme.colorScheme.error)
        ActionPill(stringResource(R.string.op_start), on = true) { state.optimizeStart(screen.pc, screen.model, context, full, vision) }
    }
}

@Composable
private fun Progress(state: AppState, pc: String, o: uniffi.po_mobile.OptimizeRec, reload: () -> Unit) {
    val po = LocalPo.current
    val fraction by animateFloatAsState(if (o.total == 0u) 0f else o.done.toFloat() / o.total.toFloat(), label = "progress")
    CutCard(if (o.running) MaterialTheme.colorScheme.primary else po.ok) {
        Column(Modifier.animateContentSize(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (o.running) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                val title = when {
                    o.running -> stringResource(R.string.op_running, o.done.toInt(), o.total.toInt())
                    o.cancelled -> stringResource(R.string.op_cancelled)
                    else -> stringResource(R.string.op_finished, o.done.toInt())
                }
                Text((if (o.running) "  " else "") + title, fontSize = 15.sp, fontWeight = FontWeight.Bold)
            }
            LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
            o.current?.let { Text(stringResource(R.string.op_current, it), fontSize = 13.sp) }
            // Kept from an earlier run: when, with which engine build exactly, whether it still holds.
            if (o.saved || o.engineLabel.isNotBlank()) Text(stringResource(R.string.op_saved_on, o.date, o.engineLabel.ifBlank { o.engineVersion.ifBlank { "?" } }), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (o.stale && o.otherMachine) Text(stringResource(R.string.op_stale), fontSize = 13.sp, color = po.warn)
            val time = buildString {
                append(stringResource(R.string.op_elapsed, duration(o.elapsedSecs)))
                if (o.running && o.etaSecs > 0u) append(" · " + stringResource(R.string.op_eta, duration(o.etaSecs)))
            }
            Text(time, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            o.bestLabel?.let { Text(stringResource(R.string.op_best, it), fontSize = 14.sp, color = po.ok, fontWeight = FontWeight.Bold) }
            o.bestWriteTps?.let { w -> Text(stringResource(R.string.op_speeds, w.toInt(), (o.bestReadTps ?: 0.0).toInt()), fontSize = 13.sp, color = po.ok) }
            // How right its answers are, against the plain setting's: a faster setting that answers worse is not kept.
            o.bestQuality?.let { q -> Text(stringResource(R.string.op_quality, q, o.baselineQuality ?: "-"), fontSize = 13.sp) }
            if (o.error != null) Text(o.error!!, fontSize = 13.sp, color = MaterialTheme.colorScheme.error)
            when {
                o.running -> ActionPill(stringResource(R.string.op_cancel)) { state.optimizeCancel(pc) }
                o.applied -> Text(stringResource(R.string.op_applied), fontSize = 13.sp, color = po.ok)
                // Measured on other hardware: shown, to be redone here ("Start over"), never applied.
                o.otherMachine -> {}
                o.bestLabel != null -> {
                    ActionPill(stringResource(R.string.op_apply), on = true) {
                        if (o.saved) state.optimizeApplySaved(pc, o.model) { reload() } else { state.optimizeApply(pc); reload() }
                    }
                    Text(stringResource(R.string.op_apply_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}

/** A setting measured: its writing speed as a bar against the fastest, its reading, or why it failed. */
@Composable
private fun StepCard(step: OptimizeStepRec, fastest: Double) {
    val po = LocalPo.current
    CutCard(if (step.best) po.ok else if (step.error != null) po.warn else MaterialTheme.colorScheme.outline) {
        Text(step.label, fontSize = 15.sp, fontWeight = if (step.best) FontWeight.Bold else FontWeight.Normal)
        val w = step.writeTps
        if (w != null) {
            val share by animateFloatAsState((w / fastest).toFloat().coerceIn(0.02f, 1f), label = "bar")
            Box(Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(4.dp)).background(MaterialTheme.colorScheme.surfaceVariant)) {
                Box(Modifier.fillMaxWidth(share).fillMaxHeight().background(if (step.best) po.ok else MaterialTheme.colorScheme.primary))
            }
            Text(stringResource(R.string.op_speeds, w.toInt(), (step.readTps ?: 0.0).toInt()), fontSize = 13.sp)
        }
        step.quality?.let { Text(stringResource(R.string.op_step_quality, it), fontSize = 12.sp) }
        step.error?.let { Text(it.take(160), fontSize = 12.sp, color = po.warn) }
        if (step.settings.isNotBlank()) Text(step.settings, fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/**
 * The engine it was optimized with against the one Po uses now: a new version not checked yet
 * (measure the kept setting on it), what the check found, and, when it is slower or answers worse,
 * the way back to the version it was optimized with or a new optimization on this one.
 */
@Composable
private fun EngineCard(state: AppState, pc: String, o: uniffi.po_mobile.OptimizeRec, again: () -> Unit) {
    val po = LocalPo.current
    val changed = o.engineNow.isNotBlank() && o.engineLabel.isNotBlank() && o.engineNow != o.engineLabel
    val check = o.check?.takeIf { it.engineLabel == o.engineNow }
    if (!changed && check == null) return
    val bad = check != null && check.verdict in listOf("slower", "worse", "failed")
    CutCard(if (check == null) po.warn else if (bad) po.warn else po.ok) {
        Overline(stringResource(R.string.op_engine_title))
        if (check == null) {
            Text(stringResource(R.string.op_engine_changed, o.engineLabel, o.engineNow), fontSize = 14.sp)
            Text(stringResource(R.string.op_check_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            ActionPill(stringResource(R.string.op_check, o.engineNow), on = true) { state.optimizeCheck(pc, o.model) }
        } else {
            val now = check.writeTps?.toInt()?.toString() ?: "-"
            val was = o.bestWriteTps?.toInt()?.toString() ?: "-"
            Text(stringResource(R.string.op_check_result, check.engineLabel, now, was, check.quality ?: "-", o.bestQuality ?: "-"), fontSize = 14.sp)
            Text(
                stringResource(
                    when (check.verdict) {
                        "faster" -> R.string.op_verdict_faster
                        "slower" -> R.string.op_verdict_slower
                        "worse" -> R.string.op_verdict_worse
                        "failed" -> R.string.op_verdict_failed
                        else -> R.string.op_verdict_same
                    },
                ),
                fontSize = 14.sp, fontWeight = FontWeight.SemiBold, color = if (bad) po.warn else po.ok,
            )
            check.error?.let { Text(it.take(200), fontSize = 12.sp, color = po.warn) }
        }
        if (bad || check == null) {
            o.engineBack?.let { ActionPill(stringResource(R.string.op_back, o.engineLabel)) { state.optimizeEngineBack(pc, o.model) { state.loadOptimize(pc) } } }
        }
        if (bad) ActionPill(stringResource(R.string.op_reoptimize, o.engineNow)) { again() }
    }
}

