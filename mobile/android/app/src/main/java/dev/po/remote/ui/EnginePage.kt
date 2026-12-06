package dev.po.remote.ui

import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.ModalBottomSheet
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import dev.po.remote.Screen
import uniffi.po_mobile.EngineRec

/** The version an engine reports, without its build details: "1.1.0-dev". */
private fun short(version: String?): String? = version?.substringBefore(" (")?.trim()

/** The newest release Po could install, when it is not the one installed. */
private fun update(e: EngineRec): String? {
    val latest = e.latest ?: return null
    val installed = short(e.version)?.trimStart('v')
    return latest.takeIf { it.trimStart('v') != installed && e.installs.none { i -> i.release == it } }
}

/**
 * The PC page's engines: one card each, what it is in one line and a mark when something waits
 * (an update, a version Po does not support); a touch opens the engine's own page.
 */
@Composable
internal fun EngineSummaries(state: AppState, pc: String?) {
    LaunchedEffect(pc) { pc?.let { state.loadEngines(it) } }
    val engines = state.engines ?: return
    Overline(stringResource(R.string.en_title))
    if (engines.isEmpty()) Text(stringResource(R.string.en_none), color = MaterialTheme.colorScheme.onSurfaceVariant)
    engines.forEach { e ->
        val color = engineColor(e.kind)
        CutCard(color, onClick = { state.go(Screen.Engine(e.kind)) }) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (e.ports.isNotEmpty()) LiveDot(color, 10.dp) else Box(Modifier.size(10.dp))
                Spacer(Modifier.width(10.dp))
                Text(e.name, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                Text(short(e.version) ?: stringResource(R.string.eg_not_found), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            val notes = buildList {
                if (e.ports.isNotEmpty()) add(stringResource(R.string.en_serving) + e.loaded.firstOrNull()?.let { " $it" }.orEmpty())
                if (e.recommended && e.certified != null && e.version != null && !e.certifiedOk) add(stringResource(R.string.eg_not_supported_short))
                update(e)?.let { add(stringResource(R.string.eg_update_short, it)) }
            }
            if (notes.isNotEmpty()) Text(notes.joinToString(" · "), fontSize = 12.sp, color = if (notes.size > 1 || !e.certifiedOk) LocalPo.current.warn else MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
    }
}

/**
 * An engine's own page (ComfyUI, Strata, llama.cpp…), its information in cards of their own: the
 * install found and whether Po supports its version; the version Po supports; the update to the
 * latest stable, with its risk when Po has not tested it yet; the versions Po installed itself;
 * asking for the support of this version (only while it is not supported and not asked yet).
 */
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
internal fun EnginePage(state: AppState, kind: String) {
    val pc = state.hardwarePc ?: state.pcs.firstOrNull { it.reachable }?.id
    val context = LocalContext.current
    var status by remember { mutableStateOf<uniffi.po_mobile.SupportStatusRec?>(null) }
    var task by remember { mutableStateOf<uniffi.po_mobile.EngineTaskRec?>(null) }
    var following by remember { mutableStateOf(false) }
    var confirming by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    var asking by remember { mutableStateOf(false) }
    var locating by remember { mutableStateOf(false) }
    LaunchedEffect(pc, kind) {
        if (pc == null) return@LaunchedEffect
        state.loadEngines(pc)
        state.supportStatus(pc, kind) { status = it }
        state.engineTask(pc, kind) { t -> task = t; following = t != null && t.stage != "done" && t.stage != "failed" }
    }
    LaunchedEffect(following) {
        while (following && pc != null) {
            kotlinx.coroutines.delay(1000)
            state.engineTask(pc, kind) { t ->
                task = t
                if (t == null || t.stage == "done" || t.stage == "failed") {
                    following = false
                    state.loadEngines(pc)
                    state.supportStatus(pc, kind) { status = it }
                }
            }
        }
    }
    BackHandler { state.back() }
    val e = state.engines?.firstOrNull { it.kind == kind }
    Ground {
        Box(Modifier.fillMaxSize()) {
            DotSky()
            Column(Modifier.fillMaxSize().statusBarsPadding()) {
                PageTop(e?.name ?: kind, onBack = { state.back() }) {
                    IconButton(onClick = { pc?.let { state.loadEngines(it); state.supportStatus(it, kind) { s -> status = s } } }) { Icon(Icons.Default.Refresh, stringResource(R.string.refresh)) }
                }
                if (e == null || pc == null) {
                    Box(Modifier.fillMaxWidth().padding(40.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp) }
                    return@Column
                }
                val po = LocalPo.current
                Column(
                    Modifier.navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 32.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    val supported = status?.supported ?: e.certifiedOk
                    // 1. What is installed.
                    CutCard(engineColor(e.kind)) {
                        Overline(stringResource(R.string.eg_installed))
                        if (e.version == null) {
                            Text(stringResource(R.string.eg_not_found_long), fontSize = 14.sp)
                        } else {
                            Text(short(e.version)!!, fontSize = 22.sp, fontWeight = FontWeight.Bold)
                            if (e.version != short(e.version)) Text(e.version!!, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            e.path?.let { Text(it, fontSize = 11.sp, fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis) }
                            Text(
                                if (e.usesPo) stringResource(R.string.eg_by_po) else stringResource(R.string.eg_by_you),
                                fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            if (e.ports.isNotEmpty()) Text(stringResource(R.string.en_serving) + e.loaded.firstOrNull()?.let { " $it" }.orEmpty(), fontSize = 13.sp, color = po.ok)
                            if (e.certified != null) Text(
                                if (supported) stringResource(R.string.eg_supported) else stringResource(R.string.eg_not_supported),
                                fontSize = 13.sp, fontWeight = FontWeight.SemiBold, color = if (supported) po.ok else po.warn,
                            )
                        }
                        // Somewhere Po did not look: the user shows it, on the PC's folders.
                        if (kind == "llama.cpp" || kind == "strata") {
                            ActionPill(stringResource(R.string.eg_locate)) { locating = true }
                        }
                    }
                    // Every version of the engine on the PC, the user's and Po's: one touch to switch.
                    if (e.versions.size > 1) {
                        CutCard(engineColor(e.kind)) {
                            Overline(stringResource(R.string.eg_versions))
                            e.versions.forEach { v ->
                                Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Column(Modifier.weight(1f)) {
                                        Text(
                                            // "1.1.0-dev (build 12973, commit …)" -> "1.1.0-dev · build 12973": builds tell versions apart.
                                            (v.version?.substringBefore(", commit")?.replace(" (", " · ")?.removeSuffix(")") ?: "?") + if (v.active) "  ✓" else "",
                                            fontWeight = FontWeight.SemiBold,
                                            color = if (v.active) po.ok else MaterialTheme.colorScheme.onSurface,
                                        )
                                        Text(
                                            stringResource(if (v.byPo) R.string.eg_version_po else R.string.eg_version_yours) + " · " + v.path,
                                            fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                    if (!v.active) ActionPill(stringResource(R.string.en_po_use)) { state.engineSelect(pc, kind, v.path) }
                                }
                            }
                            Text(stringResource(R.string.eg_versions_text), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    // 2. The version Po supports.
                    e.certified?.let { checked ->
                        CutCard(po.ok) {
                            Overline(stringResource(R.string.eg_checked_title))
                            Text(checked, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                            Text(stringResource(R.string.eg_checked_text), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            // What installing it does, said before it is done: nothing is installed unasked.
                            if (e.installable && e.installs.none { it.release == checked }) {
                                Text(stringResource(R.string.eg_install_isolated), fontSize = 13.sp)
                            }
                            if (e.installable && !supported && e.installs.none { it.release == checked } && !following) {
                                ActionPill(stringResource(R.string.eg_install_checked, checked), on = true, color = po.ok) { state.engineInstall(pc, kind, latest = false) { following = true } }
                            }
                        }
                    }
                    // 3. An update to the latest stable release.
                    update(e)?.let { latest ->
                        val tested = latest == e.certified
                        CutCard(if (tested) po.ok else po.warn) {
                            Overline(stringResource(R.string.eg_update_title))
                            Text(latest, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                            Text(
                                if (tested) stringResource(R.string.eg_update_tested) else stringResource(R.string.eg_update_untested),
                                fontSize = 13.sp, color = if (tested) MaterialTheme.colorScheme.onSurfaceVariant else po.warn,
                            )
                            if (e.installable && !following) {
                                ActionPill(stringResource(R.string.eg_update_to, latest), on = true, color = if (tested) po.ok else po.warn) {
                                    if (tested) state.engineInstall(pc, kind, latest = true) { following = true } else confirming = latest to true
                                }
                            } else if (!e.installable) {
                                Text(stringResource(R.string.eg_update_by_hand), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                    // llama.cpp's newest build: its releases are rare, its builds daily (a new model's
                    // support lands there first). Not checked by anyone: said before it is installed.
                    e.newest?.takeIf { n -> e.version?.contains("build ${n.removePrefix("b")}") != true && e.installs.none { it.folder.startsWith(n) } }?.let { newest ->
                        CutCard(po.warn) {
                            Overline(stringResource(R.string.eg_newest_title))
                            Text(newest, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                            Text(stringResource(R.string.eg_newest_text), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            if (e.installable && !following) {
                                ActionPill(stringResource(R.string.eg_update_to, newest), on = true, color = po.warn) { state.engineInstallNewest(pc, kind) { following = true } }
                            }
                        }
                    }
                    // An install running.
                    task?.takeIf { following || it.stage == "failed" }?.let { t ->
                        CutCard(MaterialTheme.colorScheme.primary) {
                            Overline(stringResource(R.string.eg_installing))
                            val fraction = if (t.totalBytes > 0u) (t.doneBytes.toFloat() / t.totalBytes.toFloat()).coerceIn(0f, 1f) else 0f
                            Text(t.folder, fontSize = 13.sp)
                            if (t.stage != "failed") LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
                            if (t.stage == "downloading") Text("${t.doneBytes / 1_048_576u} / ${t.totalBytes / 1_048_576u} Mo", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            t.error?.let { Text(it, fontSize = 12.sp, color = MaterialTheme.colorScheme.error) }
                        }
                    }
                    // 4. The versions Po installed itself.
                    if (e.installs.isNotEmpty()) {
                        CutCard(MaterialTheme.colorScheme.outlineVariant) {
                            Overline(stringResource(R.string.en_po_title))
                            e.installs.forEach { i ->
                                // Po's Strata runs its active version (which Strata starts the user's own
                                // models is set apart): the active one is in use.
                                val inUse = i.active && (e.usesPo || kind == "strata")
                                Row(Modifier.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Column(Modifier.weight(1f)) {
                                        Text(i.release + if (inUse) "  ✓" else "", fontWeight = FontWeight.SemiBold, color = if (inUse) po.ok else MaterialTheme.colorScheme.onSurface)
                                        Text("${i.backend} · ${(i.bytes / 1_048_576u)} Mo", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                    if (!inUse) ActionPill(stringResource(R.string.en_po_use)) { state.engineUse(pc, kind, i.folder) }
                                    if (!i.active) {
                                        Spacer(Modifier.width(6.dp))
                                        ActionPill(stringResource(R.string.en_po_remove), color = MaterialTheme.colorScheme.error) { state.engineRemove(pc, kind, i.folder) }
                                    }
                                }
                            }
                            if (e.usesPo && kind != "strata") ActionPill(stringResource(R.string.eg_use_yours)) { state.engineUse(pc, kind, null) }
                            // Po's version follows the one Po recommends, unless the user keeps it as it is.
                            Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                                Column(Modifier.weight(1f)) {
                                    Text(stringResource(R.string.eg_auto_update), fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                                    Text(stringResource(R.string.eg_auto_update_text), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                androidx.compose.material3.Switch(checked = e.autoUpdate, onCheckedChange = { state.engineAutoUpdate(pc, kind, it) })
                            }
                        }
                    }
                    // Its health, checked on demand: what is right, what is not, and why.
                    if (kind in listOf("llama.cpp", "strata", "comfyui") && e.path != null) {
                        var checks by remember(kind) { mutableStateOf<List<uniffi.po_mobile.HealthCheckRec>?>(null) }
                        var checking by remember(kind) { mutableStateOf(false) }
                        val bad = checks?.any { !it.ok } == true
                        CutCard(if (checks == null) MaterialTheme.colorScheme.outlineVariant else if (bad) po.warn else po.ok) {
                            Overline(stringResource(R.string.eg_health_title))
                            checks?.forEach { c ->
                                Row(Modifier.padding(vertical = 3.dp), verticalAlignment = Alignment.Top) {
                                    Text(if (c.ok) "✓" else "✗", color = if (c.ok) po.ok else po.warn, fontWeight = FontWeight.Bold, modifier = Modifier.width(22.dp))
                                    Column(Modifier.weight(1f)) {
                                        Text(c.label, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                                        // A path reads as one, in the mono font, cut anywhere rather than at its first ":".
                                        val path = c.detail.length > 3 && c.detail[1] == ':' && (c.detail[2] == '\\' || c.detail[2] == '/')
                                        // A break allowed after each separator: the line fills, instead of "C:" alone.
                                        Text(if (path) c.detail.replace("\\", "\\​") else c.detail, fontSize = if (path) 11.sp else 12.sp, fontFamily = if (path) FontFamily.Monospace else null, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                        // What would set it right, one touch away.
                                        val fix = c.fix
                                        when {
                                            fix == "install" -> ActionPill(stringResource(R.string.eg_fix_install, e.certified ?: ""), on = true, color = po.ok) {
                                                state.engineInstall(pc, kind, latest = false) { following = true }
                                            }
                                            fix != null && fix.startsWith("use:") -> ActionPill(stringResource(R.string.eg_fix_use), on = true, color = po.ok) {
                                                state.engineUse(pc, kind, fix.removePrefix("use:")); checks = null
                                            }
                                            fix == "support" && status?.issue == null -> ActionPill(stringResource(R.string.sp_ask), color = po.warn) { asking = true }
                                        }
                                    }
                                }
                            }
                            if (checking) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                                    Spacer(Modifier.width(8.dp))
                                    Text(stringResource(R.string.eg_health_checking), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            } else {
                                ActionPill(stringResource(if (checks == null) R.string.eg_health_check else R.string.eg_health_again)) {
                                    checking = true
                                    state.engineHealth(pc, kind) { checks = it ?: checks; checking = false }
                                }
                            }
                        }
                    }
                    // What the engine itself recommends to run (Strata's README).
                    if (e.suggested.isNotEmpty()) {
                        CutCard(MaterialTheme.colorScheme.outlineVariant) {
                            Overline(stringResource(R.string.eg_suggested))
                            e.suggested.forEach { Text(it, fontSize = 13.sp) }
                        }
                    }
                    // 5. Its support asked of Po's developers: while not supported and not asked yet.
                    if (e.recommended && e.version != null && status != null && !supported) {
                        CutCard(po.warn) {
                            Overline(stringResource(R.string.eg_support_title))
                            val issue = status?.issue
                            if (issue != null) {
                                Text(stringResource(R.string.eg_support_asked, short(e.version)!!), fontSize = 13.sp)
                                ActionPill(stringResource(R.string.sp_see)) { runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(issue))) } }
                            } else {
                                Text(stringResource(R.string.eg_support_text, short(e.version)!!), fontSize = 13.sp)
                                ActionPill(stringResource(R.string.sp_ask), on = true, color = po.warn) { asking = true }
                            }
                        }
                    }
                }
            }
        }
    }
    if (locating && pc != null) {
        ModalBottomSheet(onDismissRequest = { locating = false }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
            Column(Modifier.navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp)) {
                Text(stringResource(R.string.eg_locate_title, state.engines?.firstOrNull { it.kind == kind }?.name ?: kind), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(bottom = 8.dp))
                FolderPicker(state, pc, null, stringResource(R.string.eg_locate_here), onBack = { locating = false }) { folder ->
                    locating = false
                    state.engineLocate(pc, kind, folder)
                }
            }
        }
    }
    confirming?.let { (version, latest) ->
        AlertDialog(
            onDismissRequest = { confirming = null },
            title = { Text(stringResource(R.string.eg_risk_title)) },
            text = { Text(stringResource(R.string.eg_risk_text, version, e?.certified ?: "-")) },
            confirmButton = { TextButton(onClick = { confirming = null; pc?.let { state.engineInstall(it, kind, latest) { following = true } } }) { Text(stringResource(R.string.eg_risk_go)) } },
            dismissButton = { TextButton(onClick = { confirming = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    if (asking && pc != null && e != null) SupportSheet(state, pc, kind, e.name) {
        asking = false
        state.supportStatus(pc, kind) { status = it }
    }
}
