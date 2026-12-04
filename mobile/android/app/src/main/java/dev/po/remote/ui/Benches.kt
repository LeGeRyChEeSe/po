package dev.po.remote.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import kotlinx.coroutines.delay
import uniffi.po_mobile.BenchRec

/**
 * Po's benchmarks: the models measured on the PC, the latest first - how fast each writes and
 * reads, how it keeps a long context, how right it is, with the engine and settings it ran with.
 * The fastest writer is marked; the loaded model is measured from here.
 */
@Composable
fun BenchesScreen(state: AppState) {
    val pc = state.pcs.firstOrNull { it.reachable }?.id
    val benches = state.benches
    val running = benches?.running
    LaunchedEffect(pc) { pc?.let { state.loadBenches(it) } }
    // A measure in progress is followed: its step, then its result.
    LaunchedEffect(running != null, pc) {
        while (running != null && pc != null) {
            delay(2000)
            state.loadBenches(pc)
        }
    }
    BackHandler { state.back() }
    Ground {
        Box(Modifier.fillMaxSize()) {
            DotSky()
            Column(Modifier.fillMaxSize().statusBarsPadding()) {
                PageTop(stringResource(R.string.bn_title), onBack = { state.back() }) {
                    IconButton(onClick = { pc?.let { state.loadBenches(it) } }) { Icon(Icons.Default.Refresh, stringResource(R.string.refresh)) }
                }
                val list = benches?.benches.orEmpty()
                val fastest = list.mapNotNull { it.writeTps }.maxOrNull()
                LazyColumn(
                    Modifier.fillMaxSize().navigationBarsPadding(),
                    contentPadding = androidx.compose.foundation.layout.PaddingValues(start = 16.dp, end = 16.dp, bottom = 32.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    item {
                        CutCard(MaterialTheme.colorScheme.primary) {
                            if (running != null) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                                    Text("  " + stringResource(R.string.bn_running, running), fontSize = 14.sp)
                                }
                            } else {
                                Text(stringResource(R.string.bn_measure_text), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                ActionPill(stringResource(R.string.bn_measure), on = true) { pc?.let { state.benchRun(it) } }
                            }
                        }
                    }
                    if (benches != null && list.isEmpty()) item {
                        Text(stringResource(R.string.bn_none), color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    items(list, key = { it.id }) { b -> BenchCard(b, best = b.writeTps != null && b.writeTps == fastest && list.size > 1) }
                }
            }
        }
    }
}

@Composable
private fun BenchCard(b: BenchRec, best: Boolean) {
    val po = LocalPo.current
    CutCard(if (best) po.ok else engineColor(b.engine.lowercase())) {
        Text(b.model, fontSize = 18.sp, fontWeight = FontWeight.Bold)
        val sub = listOf(b.label, listOf(b.engine, b.engineVersion).filter { it.isNotBlank() }.joinToString(" ")).filter { it.isNotBlank() }.joinToString(" · ")
        if (sub.isNotBlank()) Text(sub, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        // The figures first, large: writing, reading.
        Row(Modifier.fillMaxWidth().padding(top = 4.dp), horizontalArrangement = Arrangement.spacedBy(20.dp)) {
            b.writeTps?.let { Figure("%.0f".format(it), stringResource(R.string.bn_write), if (best) po.ok else MaterialTheme.colorScheme.onSurface) }
            b.readTps?.let { Figure("%.0f".format(it), stringResource(R.string.bn_read), MaterialTheme.colorScheme.onSurface) }
            if (b.humanevalOk != null && b.humanevalTotal != null) Figure("${b.humanevalOk}/${b.humanevalTotal}", "HumanEval", MaterialTheme.colorScheme.onSurface)
            if (b.editOk != null && b.editTotal != null) Figure("${b.editOk}/${b.editTotal}", stringResource(R.string.bn_edit), MaterialTheme.colorScheme.onSurface)
        }
        if (b.long.isNotEmpty()) {
            Overline(stringResource(R.string.bn_long), modifier = Modifier.padding(top = 6.dp))
            b.long.forEach { l ->
                Text(
                    stringResource(R.string.bn_long_line, (l.tokens / 1000u).toInt(), l.readTps.toInt(), l.writeTps.toInt(), l.needles),
                    fontSize = 13.sp,
                    color = if (l.needles.startsWith("3/3")) MaterialTheme.colorScheme.onSurface else po.warn,
                )
            }
        }
        if (b.settings.isNotBlank()) Text(b.settings, fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (b.notes.isNotBlank()) Text(b.notes, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(listOf(b.date, b.machine).filter { it.isNotBlank() }.joinToString(" · "), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun Figure(value: String, label: String, color: Color) {
    Column {
        Text(value, fontSize = 22.sp, fontWeight = FontWeight.Bold, color = color)
        Text(label, fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
