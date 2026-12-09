package dev.po.remote.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import dev.po.remote.Screen
import kotlinx.coroutines.delay
import uniffi.po_mobile.ModelChoiceRec
import uniffi.po_mobile.OptimizeRec

/** Where a model of the PC stands with its optimization, and why one is worth running. */
private enum class Standing { Running, Never, Redo, NotUsed, Done }

private data class Entry(val model: ModelChoiceRec, val kept: OptimizeRec?, val standing: Standing)

/**
 * The optimization kept for a model, as the PC finds it: by its id or the name it was asked
 * under, whatever the case, this PC's first. Never by its label: two files of a model share it
 * (seen: a llama.cpp run shown for the Strata build of Qwen4).
 */
private fun keptFor(m: ModelChoiceRec, all: List<OptimizeRec>): OptimizeRec? =
    all.filter { it.model.equals(m.id, ignoreCase = true) || it.asked.equals(m.id, ignoreCase = true) }.minByOrNull { if (it.otherMachine) 1 else 0 }

private fun standingOf(m: ModelChoiceRec, kept: OptimizeRec?, running: Boolean): Standing = when {
    running -> Standing.Running
    kept == null -> if (m.optimizedWriting != null) Standing.Done else Standing.Never
    kept.otherMachine || kept.stale -> Standing.Redo
    kept.engineNow.isNotBlank() && kept.engineLabel.isNotBlank() && kept.engineNow != kept.engineLabel -> Standing.Redo
    !kept.applied -> Standing.NotUsed
    else -> Standing.Done
}

/**
 * Every model of the PC by its optimization: the one running (its step, the time left, the PC's
 * cards and memory, stopped in one touch), those worth optimizing first (never done, or done on
 * another engine or hardware - the most used first), then those done. One touch starts one with
 * its own context; a model's page keeps the other choices.
 */
@Composable
fun OptimizationsScreen(state: AppState, pc: String) {
    val o = state.optimizeFor(pc)
    val running = o?.running == true
    LaunchedEffect(pc) {
        state.loadModelChoices(pc)
        state.loadOptimizations(pc)
        while (true) {
            val was = state.optimizeFor(pc)?.running == true
            state.loadOptimize(pc)
            state.refreshUsage(pc)
            delay(if (was) 2000 else 5000)
            // A run that just ended is now among the kept ones.
            if (was && state.optimizeFor(pc)?.running != true) {
                state.loadOptimizations(pc)
                state.loadModelChoices(pc)
            }
        }
    }
    BackHandler { state.back() }
    val all = state.optimizationsFor(pc).orEmpty()
    val rows = state.modelChoices.orEmpty().map { m ->
        val kept = keptFor(m, all)
        Entry(m, kept, standingOf(m, kept, running && state.optimizeIsFor(pc, m.id)))
    }
    // Worth doing first: the default model, the favourites, the most used; never done before redo.
    // A best not used is done: the setting kept may be the user's choice (one that answers better).
    val todo = rows.filter { it.standing == Standing.Never || it.standing == Standing.Redo }
        .sortedWith(compareByDescending<Entry> { it.model.default }.thenByDescending { it.model.favorite }.thenByDescending { it.model.measuredAnswers }.thenBy { it.standing.ordinal })
    val done = rows.filter { it.standing == Standing.Done || it.standing == Standing.NotUsed }.sortedByDescending { it.kept?.date ?: "" }
    Ground {
        Box(Modifier.fillMaxSize()) {
            DotSky()
            Column(Modifier.fillMaxSize().statusBarsPadding()) {
                PageTop(stringResource(R.string.ops_title), onBack = { state.back() })
                LazyColumn(
                    Modifier.fillMaxSize().navigationBarsPadding(),
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 32.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    if (o != null && running) item { RunningCard(state, pc, o) }
                    // A start refused (a model loaded, the cards taken) or a run that failed: said here,
                    // where it was asked (seen: a touch on Optimize that did nothing visible).
                    if (o != null && !running && o.error != null) item {
                        CutCard(LocalPo.current.broken) {
                            Text(o.model.ifBlank { o.asked }, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                            Text(o.error!!, fontSize = 13.sp, color = LocalPo.current.broken)
                        }
                    }
                    item { ResourcesCard(state.usage) }
                    if (state.modelChoices == null) item { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) }
                    if (todo.isNotEmpty()) {
                        item { Overline(stringResource(R.string.ops_todo), modifier = Modifier.padding(top = 6.dp)) }
                        items(todo, key = { "todo:" + it.model.id }) { ModelRow(state, pc, it, busy = running) }
                    }
                    if (done.isNotEmpty()) {
                        item { Overline(stringResource(R.string.ops_done), modifier = Modifier.padding(top = 6.dp)) }
                        items(done, key = { "done:" + it.model.id }) { ModelRow(state, pc, it, busy = running) }
                    }
                }
            }
        }
    }
}

/** The run in progress: which model, its step, the time left, stopped in one touch. */
@Composable
private fun RunningCard(state: AppState, pc: String, o: OptimizeRec) {
    val fraction by animateFloatAsState(if (o.total == 0u) 0f else o.done.toFloat() / o.total.toFloat(), label = "progress")
    CutCard(MaterialTheme.colorScheme.primary, onClick = { state.go(Screen.Optimize(pc, o.asked.ifBlank { o.model }, o.model)) }) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            Text("  " + o.model, fontSize = 15.sp, fontWeight = FontWeight.Bold)
        }
        LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
        Text(stringResource(R.string.op_running, o.done.toInt(), o.total.toInt()) + (o.current?.let { " · $it" } ?: ""), fontSize = 13.sp)
        val time = buildString {
            append(stringResource(R.string.op_elapsed, duration(o.elapsedSecs)))
            if (o.etaSecs > 0u) append(" · " + stringResource(R.string.op_eta, duration(o.etaSecs)))
        }
        Text(time, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        o.bestLabel?.let { best ->
            val speed = o.bestWriteTps?.let { " · ${it.toInt()} t/s" } ?: ""
            Text(stringResource(R.string.op_best, best) + speed, fontSize = 13.sp, color = LocalPo.current.ok)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ActionPill(stringResource(R.string.ops_follow), on = true) { state.go(Screen.Optimize(pc, o.asked.ifBlank { o.model }, o.model)) }
            ActionPill(stringResource(R.string.op_cancel), color = LocalPo.current.broken) { state.optimizeCancel(pc) }
        }
    }
}

/** A model: where it stands, why it is worth optimizing, one touch to start (or stop) it. */
@Composable
private fun ModelRow(state: AppState, pc: String, row: Entry, busy: Boolean) {
    val po = LocalPo.current
    val m = row.model
    val k = row.kept
    val edge = when (row.standing) {
        Standing.Running -> Tone.Running.color()
        Standing.Done, Standing.NotUsed -> po.done
        Standing.Redo -> po.attention
        Standing.Never -> po.todo
    }
    CutCard(edge, onClick = { state.go(Screen.Optimize(pc, m.id, m.label)) }) {
        Text(m.label, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
        // Two files of a model share its name: told apart by their engine and quantization.
        Text(listOfNotNull(m.engine.ifBlank { null }, m.quant, m.variant).joinToString(" · "), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        val why = when (row.standing) {
            Standing.Running -> stringResource(R.string.ops_running)
            Standing.Never -> when {
                m.default -> stringResource(R.string.ops_never_default)
                m.measuredAnswers > 0u -> stringResource(R.string.ops_never_used, m.measuredAnswers.toInt())
                else -> stringResource(R.string.ops_never)
            }
            Standing.Redo -> when {
                k?.otherMachine == true -> stringResource(R.string.ops_redo_machine)
                k != null && k.engineNow.isNotBlank() && k.engineNow != k.engineLabel -> stringResource(R.string.ops_redo_engine, k.engineLabel, k.engineNow)
                else -> stringResource(R.string.ops_redo)
            }
            Standing.NotUsed -> stringResource(R.string.ops_not_used, k?.bestLabel ?: "-")
            Standing.Done -> stringResource(R.string.ops_done_on, k?.date?.take(10) ?: "-", k?.bestLabel ?: "-")
        }
        Text(why, fontSize = 13.sp, color = if (row.standing == Standing.Done || row.standing == Standing.NotUsed) MaterialTheme.colorScheme.onSurfaceVariant else edge)
        val speed = k?.bestWriteTps?.toInt() ?: m.optimizedWriting?.toInt()
        if (speed != null && row.standing != Standing.Running) Text(stringResource(R.string.ops_speed, speed), fontSize = 12.sp, color = po.ok)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            when {
                row.standing == Standing.Running -> ActionPill(stringResource(R.string.op_cancel), color = po.broken) { state.optimizeCancel(pc) }
                // One at a time on the PC: the others wait for it.
                busy -> Text(stringResource(R.string.ops_wait), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                else -> {
                    // Its own context, the quick search: the model's page keeps the other choices.
                    val again = row.standing == Standing.Done || row.standing == Standing.NotUsed
                    ActionPill(stringResource(if (again) R.string.ops_again else R.string.op_short), on = !again) {
                        state.optimizeStart(pc, m.id, 0u, false)
                    }
                    if (row.standing == Standing.NotUsed && k != null) {
                        ActionPill(stringResource(R.string.op_apply)) { state.optimizeApplySaved(pc, k.model) { state.loadOptimizations(pc) } }
                    }
                }
            }
        }
    }
}

/**
 * The PC as the optimization finds it: each card's memory and load, the processor and the memory.
 * A try needs the cards free - what holds them shows here.
 */
@Composable
internal fun ResourcesCard(usage: uniffi.po_mobile.UsageRec?) {
    CutCard(MaterialTheme.colorScheme.outline) {
        Overline(stringResource(R.string.ops_resources))
        if (usage == null) {
            CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            return@CutCard
        }
        usage.gpus.forEachIndexed { i, g ->
            val total = g.vramTotalMib.toLong().coerceAtLeast(1)
            val temp = g.temperatureC?.let { " · $it °C" } ?: ""
            Text(
                "GPU $i · ${g.name.removePrefix("NVIDIA ").removePrefix("GeForce ")} · ${g.percent.toInt()} %$temp",
                fontSize = 13.sp, fontWeight = FontWeight.Medium,
            )
            Text(stringResource(R.string.context_gb_of, g.vramUsedMib.toLong() / 1024.0, total / 1024.0), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            UsageBar(g.vramUsedMib.toFloat() / total, height = 6)
        }
        val ram = usage.ramTotalMib.toLong().coerceAtLeast(1)
        Text(
            stringResource(R.string.ops_system, usage.cpuPercent.toInt(), usage.ramUsedMib.toLong() / 1024.0, ram / 1024.0),
            fontSize = 13.sp, fontWeight = FontWeight.Medium, modifier = Modifier.padding(top = 4.dp),
        )
        UsageBar(usage.ramUsedMib.toFloat() / ram, height = 6)
    }
}

internal fun duration(secs: ULong): String {
    if (secs < 90u) return "$secs s"
    val minutes = (secs + 30u) / 60u
    return if (minutes < 90u) "$minutes min" else "${minutes / 60u} h ${minutes % 60u} min"
}
