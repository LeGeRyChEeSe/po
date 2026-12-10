package dev.po.remote.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R

/**
 * The PC's engines in one block: each with its colour, its version, whether it serves now (and
 * what), how many models it can run. The two Po drives itself say so.
 */
@Composable
internal fun EnginesBlock(state: AppState, pc: String?) {
    LaunchedEffect(pc) { pc?.let { state.loadEngines(it) } }
    val engines = state.engines
    if (engines == null) {
        // Never asked on this phone yet: the PC's survey takes a few seconds.
        Column {
            Overline(stringResource(R.string.en_title), modifier = Modifier.padding(bottom = 6.dp))
            androidx.compose.material3.LinearProgressIndicator(Modifier.fillMaxWidth().clip(RoundedCornerShape(2.dp)))
        }
        return
    }
    Column {
        Overline(stringResource(R.string.en_title), modifier = Modifier.padding(bottom = 6.dp))
        // What the phone kept shows at once; the bar while the PC says it again.
        if (state.enginesLoading) androidx.compose.material3.LinearProgressIndicator(Modifier.fillMaxWidth().padding(bottom = 6.dp).clip(RoundedCornerShape(2.dp)))
        Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh)) {
            if (engines.isEmpty()) Text(stringResource(R.string.en_none), Modifier.padding(16.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
            engines.forEach { e ->
                Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                    val serving = e.ports.isNotEmpty()
                    if (serving) LiveDot(engineColor(e.kind), 10.dp)
                    else androidx.compose.foundation.layout.Box(Modifier.size(10.dp).clip(CircleShape).background(engineColor(e.kind).copy(alpha = 0.45f)))
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(e.name, fontWeight = FontWeight.SemiBold)
                            e.version?.let {
                                Spacer(Modifier.width(6.dp))
                                Text(it.substringBefore(" ("), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                        val what = buildList {
                            if (serving) add(stringResource(R.string.en_serving) + e.loaded.firstOrNull()?.let { " $it" }.orEmpty()) else add(stringResource(R.string.en_installed))
                            if (e.models.isNotEmpty()) add(pluralStringResource(R.plurals.en_models, e.models.size, e.models.size))
                        }
                        Text(what.joinToString(" · "), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        // The stable release checked with this Po, when another is installed (a nightly).
                        val certified = e.certified
                        if (certified != null && !e.certifiedOk) {
                            Text(stringResource(R.string.en_certified, certified), fontSize = 12.sp, color = LocalPo.current.warn)
                        }
                        // A newer stable release, not checked with this Po yet.
                        val latest = e.latest
                        if (latest != null && latest != certified) {
                            Text(stringResource(R.string.en_latest, latest), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        // What the engine itself recommends to run.
                        e.suggested.take(3).forEach { s ->
                            Text(s, fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    if (e.recommended) Text(stringResource(R.string.en_recommended), fontSize = 11.sp, color = LocalPo.current.ok, fontWeight = FontWeight.SemiBold)
                }
                if (e.installable && pc != null) PoInstalls(state, pc, e)
                // A version that works badly with Po: one touch asks for its support.
                if (e.recommended && pc != null && e.version != null) {
                    var asking by remember { mutableStateOf(false) }
                    Text(
                        stringResource(R.string.sp_ask), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.padding(start = 36.dp, bottom = 10.dp).clip(RoundedCornerShape(8.dp)).clickable { asking = true }.padding(vertical = 4.dp),
                    )
                    if (asking) SupportSheet(state, pc, e.kind, e.name) { asking = false }
                }
            }
        }
    }
}

/**
 * The versions of an engine Po installed itself, in its own folder: which one is used, going back
 * to another, removing one; installing the version checked with Po (or the latest stable), with
 * the download followed as it goes.
 */
@Composable
private fun PoInstalls(state: AppState, pc: String, e: uniffi.po_mobile.EngineRec) {
    var task by remember { mutableStateOf<uniffi.po_mobile.EngineTaskRec?>(null) }
    var following by remember { mutableStateOf(false) }
    // An install already running on the PC (started from elsewhere) is shown too.
    LaunchedEffect(pc, e.kind) { state.engineTask(pc, e.kind) { t -> task = t; following = t != null && t.stage != "done" && t.stage != "failed" } }
    LaunchedEffect(following) {
        while (following) {
            kotlinx.coroutines.delay(1000)
            state.engineTask(pc, e.kind) { t ->
                task = t
                if (t == null || t.stage == "done" || t.stage == "failed") {
                    following = false
                    state.loadEngines(pc)
                }
            }
        }
    }
    val dim = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.fillMaxWidth().padding(start = 36.dp, end = 14.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(stringResource(R.string.en_po_title), fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = dim)
        e.installs.forEach { i ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(if (i.active) "\u25CF" else "\u25CB", color = if (i.active) LocalPo.current.ok else dim, fontSize = 12.sp)
                Spacer(Modifier.width(6.dp))
                Column(Modifier.weight(1f)) {
                    Text("${i.release} \u00B7 ${i.build} \u00B7 ${i.backend}", fontSize = 13.sp)
                    Text(stringResource(R.string.en_po_size, (i.bytes / 1_048_576u).toInt()), fontSize = 11.sp, color = dim)
                }
                if (!i.active) {
                    SmallAction(stringResource(R.string.en_po_use)) { state.engineUse(pc, e.kind, i.folder) }
                    Spacer(Modifier.width(6.dp))
                    SmallAction(stringResource(R.string.en_po_remove), MaterialTheme.colorScheme.error) { state.engineRemove(pc, e.kind, i.folder) }
                }
            }
        }
        if (e.installs.isNotEmpty()) {
            if (e.usesPo) {
                Text(stringResource(R.string.en_po_used), fontSize = 12.sp, color = LocalPo.current.ok)
                SmallAction(stringResource(R.string.en_po_outside)) { state.engineUse(pc, e.kind, null) }
            } else {
                Text(stringResource(R.string.en_po_not_used), fontSize = 12.sp, color = dim)
                e.installs.firstOrNull { it.active }?.let { a -> SmallAction(stringResource(R.string.en_po_use_po)) { state.engineUse(pc, e.kind, a.folder) } }
            }
        }
        val running = task
        if (running != null && (following || running.stage == "failed")) {
            val fraction = if (running.totalBytes > 0u) (running.doneBytes.toFloat() / running.totalBytes.toFloat()).coerceIn(0f, 1f) else 0f
            val bytes = if (running.stage == "downloading") " \u00B7 ${running.doneBytes / 1_048_576u} / ${running.totalBytes / 1_048_576u} Mo" else ""
            Text(stageText(running.stage) + bytes, fontSize = 12.sp)
            if (running.stage != "failed") androidx.compose.material3.LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
            running.error?.let { Text(it, fontSize = 12.sp, color = MaterialTheme.colorScheme.error) }
        }
        if (!following) {
            val certified = e.certified
            val hasCertified = certified != null && e.installs.any { it.release == certified }
            if (certified != null && !hasCertified) {
                SmallAction(stringResource(R.string.en_po_install, certified)) { state.engineInstall(pc, e.kind, latest = false) { following = true } }
            }
            val latest = e.latest
            if (latest != null && latest != certified && e.installs.none { it.release == latest }) {
                SmallAction(stringResource(R.string.en_po_install_latest, latest)) { state.engineInstall(pc, e.kind, latest = true) { following = true } }
            }
        }
    }
}

@Composable
private fun stageText(stage: String): String = stringResource(
    when (stage) {
        "downloading" -> R.string.en_stage_downloading
        "verifying" -> R.string.en_stage_verifying
        "extracting" -> R.string.en_stage_extracting
        "testing" -> R.string.en_stage_testing
        "activating" -> R.string.en_stage_activating
        "done" -> R.string.en_stage_done
        else -> R.string.en_stage_failed
    },
)

@Composable
private fun SmallAction(text: String, color: androidx.compose.ui.graphics.Color = MaterialTheme.colorScheme.primary, onClick: () -> Unit) {
    Text(
        text, color = color, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
        modifier = Modifier.clip(RoundedCornerShape(10.dp)).border(1.dp, color.copy(alpha = 0.5f), RoundedCornerShape(10.dp)).clickable(onClick = onClick).padding(horizontal = 10.dp, vertical = 6.dp),
    )
}
