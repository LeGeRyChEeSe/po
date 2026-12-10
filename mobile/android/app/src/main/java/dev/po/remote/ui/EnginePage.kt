package dev.po.remote.ui

import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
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
import uniffi.po_mobile.EngineReleaseRec

/** The version an engine reports, without its build details: "1.1.0-dev". */
private fun short(version: String?): String? = version?.substringBefore(" (")?.trim()

/** "1.1.0-dev (build 12973, commit …)" is "1.1.0-dev · build 12973": builds tell versions apart. */
private fun versionLine(version: String?): String = version?.substringBefore(", commit")?.replace(" (", " · ")?.removeSuffix(")") ?: "?"

/** The newest release Po could install, when it is not the one installed. */
private fun update(e: EngineRec): String? {
    val latest = e.latest ?: return null
    val installed = short(e.version)?.trimStart('v')
    return latest.takeIf { it.trimStart('v') != installed && e.installs.none { i -> i.release == it } }
}

/** Whether the version in use is Po's own (in Po's folder), else one found on the PC. */
private fun activeIsPo(e: EngineRec): Boolean = e.versions.firstOrNull { it.active }?.byPo ?: e.usesPo

/** The version Po manages now (its install in use, else the latest it installed). */
private fun poVersion(e: EngineRec): String? = (e.installs.firstOrNull { it.active } ?: e.installs.firstOrNull())?.release

/** A small coloured word beside a version: "managed by Po", "in use"... */
@Composable
private fun VersionBadge(text: String, color: Color) {
    Text(
        text, Modifier.clip(RoundedCornerShape(8.dp)).background(color.copy(alpha = 0.14f)).padding(horizontal = 7.dp, vertical = 2.dp),
        fontSize = 11.sp, color = color, fontWeight = FontWeight.SemiBold, maxLines = 1,
    )
}

/**
 * The PC page's engines: one card each, its active version and who manages it, and a mark when
 * something waits (an update, a version Po did not check); a touch opens the engine's own page.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun EngineSummaries(state: AppState, pc: String?) {
    LaunchedEffect(pc) { pc?.let { state.loadEngines(it) } }
    val engines = state.engines
    Overline(stringResource(R.string.en_title))
    // Never asked on this phone yet, a bar while the PC surveys; afterwards what the phone kept
    // shows at once, the bar only while the PC says it again.
    if (engines == null || state.enginesLoading) androidx.compose.material3.LinearProgressIndicator(Modifier.fillMaxWidth().clip(RoundedCornerShape(2.dp)))
    if (engines == null) return
    val po = LocalPo.current
    if (engines.isEmpty()) Text(stringResource(R.string.en_none), color = MaterialTheme.colorScheme.onSurfaceVariant)
    engines.forEach { e ->
        val color = engineColor(e.kind)
        CutCard(color, onClick = { state.go(Screen.Engine(e.kind)) }) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (e.ports.isNotEmpty()) LiveDot(color, 10.dp) else Box(Modifier.size(10.dp))
                Spacer(Modifier.width(10.dp))
                Text(e.name, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                Text(short(e.version) ?: stringResource(R.string.eg_not_found), fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (e.version != null) VersionBadge(stringResource(if (activeIsPo(e)) R.string.vx_managed else R.string.vx_external), if (activeIsPo(e)) po.ok else MaterialTheme.colorScheme.onSurfaceVariant)
                if (e.ports.isNotEmpty()) VersionBadge(stringResource(R.string.vx_running) + e.loaded.firstOrNull()?.let { " · $it" }.orEmpty(), color)
                if (e.recommended && e.certified != null && e.version != null && !e.certifiedOk) VersionBadge(stringResource(R.string.eg_not_supported_short), po.warn)
                if (activeIsPo(e)) update(e)?.let { VersionBadge(stringResource(R.string.eg_update_short, it), po.warn) }
            }
        }
    }
}

/**
 * An engine's own page, as plain as it can be: the version active now (whose it is, whether Po
 * checked it, its update when Po manages it); every version on the PC, one touch to switch; a
 * version chosen among all those published; its health and support folded away.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun EnginePage(state: AppState, kind: String) {
    val pc = state.hardwarePc ?: state.pcs.firstOrNull { it.reachable }?.id
    val context = LocalContext.current
    var status by remember { mutableStateOf<uniffi.po_mobile.SupportStatusRec?>(null) }
    var task by remember { mutableStateOf<uniffi.po_mobile.EngineTaskRec?>(null) }
    var following by remember { mutableStateOf(false) }
    var confirming by remember { mutableStateOf<String?>(null) }
    var asking by remember { mutableStateOf(false) }
    var locating by remember { mutableStateOf(false) }
    var choosing by remember { mutableStateOf(false) }
    var more by remember { mutableStateOf(false) }
    // The version before a switch asked here: said beside the new one once it is active.
    var before by remember { mutableStateOf<String?>(null) }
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
    val install = { release: String -> if (pc != null) { before = short(e?.version); state.engineInstallRelease(pc, kind, release) { following = true } } }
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
                val supported = status?.supported ?: e.certifiedOk
                val mine = activeIsPo(e)
                Column(
                    Modifier.navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 32.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    // 1. The version active now: the one thing to know first.
                    CutCard(if (e.version == null) po.warn else if (mine) po.ok else engineColor(e.kind)) {
                        Overline(stringResource(R.string.vx_active))
                        if (e.version == null) {
                            Text(stringResource(R.string.eg_not_found_long), fontSize = 14.sp)
                        } else {
                            Text(short(e.version)!!, fontSize = 26.sp, fontWeight = FontWeight.Bold)
                            if (versionLine(e.version) != short(e.version)) Text(versionLine(e.version), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                VersionBadge(stringResource(if (mine) R.string.vx_managed else R.string.vx_external), if (mine) po.ok else MaterialTheme.colorScheme.onSurfaceVariant)
                                if (e.certified != null) VersionBadge(stringResource(if (supported) R.string.vx_compatible else R.string.vx_not_checked).substringBefore(":"), if (supported) po.ok else po.warn)
                                if (e.ports.isNotEmpty()) VersionBadge(stringResource(R.string.vx_running) + e.loaded.firstOrNull()?.let { " · $it" }.orEmpty(), engineColor(e.kind))
                            }
                            // A switch asked here, said once it is done.
                            before?.takeIf { it != short(e.version) && !following }?.let { Text(stringResource(R.string.vx_switched, short(e.version)!!, it), fontSize = 13.sp, color = po.ok, fontWeight = FontWeight.SemiBold) }
                            Text(stringResource(if (mine) R.string.vx_managed_text else R.string.vx_external_text), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            if (e.certified != null && !supported) Text(stringResource(R.string.vx_not_checked), fontSize = 13.sp, color = po.warn)
                            e.path?.let { Text(it, fontSize = 11.sp, fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis) }
                        }
                        if (!following) {
                            val ownVersion = poVersion(e)
                            when {
                                // Po's version: updated by Po, in one touch (a version Po did not check is said first).
                                mine && e.installable -> update(e)?.let { latest ->
                                    LaunchButton(stringResource(R.string.eg_update_to, latest)) { if (latest == e.certified) install(latest) else confirming = latest }
                                } ?: Text(stringResource(R.string.vx_up_to_date), fontSize = 13.sp, color = po.ok, fontWeight = FontWeight.SemiBold)
                                // Another install is used: Po's own, ready, one touch away; else one to install beside it.
                                ownVersion != null -> LaunchButton(stringResource(R.string.vx_use_po, ownVersion)) { before = short(e.version); state.engineUse(pc, kind, (e.installs.firstOrNull { it.active } ?: e.installs.first()).folder) }
                                e.installable && e.certified != null && ownVersion == null -> LaunchButton(stringResource(R.string.vx_install_po, e.certified!!)) { install(e.certified!!) }
                                !e.installable && update(e) != null -> Text(stringResource(R.string.eg_update_by_hand), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                        if (!mine) Text(poVersion(e)?.let { stringResource(R.string.vx_po_version, it) } ?: stringResource(R.string.vx_po_none), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        // Po's version follows the one Po recommends, unless the user keeps it as it is.
                        if (e.installs.isNotEmpty()) Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text(stringResource(R.string.eg_auto_update), fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                                Text(stringResource(R.string.eg_auto_update_text), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            androidx.compose.material3.Switch(checked = e.autoUpdate, onCheckedChange = { state.engineAutoUpdate(pc, kind, it) })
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
                    // 2. Every version on the PC, the user's and Po's in one list: one touch to switch.
                    VersionsOnPc(state, pc, kind, e, onSwitch = { before = short(e.version) }, onLocate = { locating = true })
                    // 3. Any published version, chosen in its list.
                    if (e.installable) CutCard(MaterialTheme.colorScheme.outlineVariant, onClick = { choosing = true }) {
                        Overline(stringResource(R.string.vx_choose))
                        Text(stringResource(R.string.vx_choose_text), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        ActionPill(stringResource(R.string.vx_choose), on = true) { choosing = true }
                    }
                    // 4. Its health, what it recommends, its support: folded until asked.
                    if (kind in listOf("llama.cpp", "strata", "comfyui") && e.path != null) {
                        val unsupported = e.recommended && e.version != null && status != null && !supported
                        CutCard(if (unsupported) po.warn else MaterialTheme.colorScheme.outlineVariant, onClick = { more = !more }) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Overline(stringResource(R.string.vx_more), modifier = Modifier.weight(1f))
                                Text(if (more) "−" else "+", fontSize = 18.sp, fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            if (more) {
                                HealthChecks(state, pc, kind, e, status, onInstall = { e.certified?.let(install) }, onAsk = { asking = true })
                                if (e.suggested.isNotEmpty()) {
                                    Overline(stringResource(R.string.eg_suggested), modifier = Modifier.padding(top = 6.dp))
                                    e.suggested.forEach { Text(it, fontSize = 13.sp) }
                                }
                                if (unsupported) {
                                    Overline(stringResource(R.string.eg_support_title), modifier = Modifier.padding(top = 6.dp))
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
        }
    }
    if (locating && pc != null) {
        ModalBottomSheet(onDismissRequest = { locating = false }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
            Column(Modifier.navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp)) {
                Text(stringResource(R.string.eg_locate_title, e?.name ?: kind), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(bottom = 8.dp))
                FolderPicker(state, pc, null, stringResource(R.string.eg_locate_here), onBack = { locating = false }) { folder ->
                    locating = false
                    state.engineLocate(pc, kind, folder)
                }
            }
        }
    }
    if (choosing && pc != null && e != null) ReleasesSheet(state, pc, kind, e, onUse = { folder -> choosing = false; before = short(e.version); state.engineUse(pc, kind, folder) }, onInstall = { tag -> choosing = false; install(tag) }) { choosing = false }
    confirming?.let { version ->
        AlertDialog(
            onDismissRequest = { confirming = null },
            title = { Text(stringResource(R.string.eg_risk_title)) },
            text = { Text(stringResource(R.string.eg_risk_text, version, e?.certified ?: "-")) },
            confirmButton = { TextButton(onClick = { confirming = null; install(version) }) { Text(stringResource(R.string.eg_risk_go)) } },
            dismissButton = { TextButton(onClick = { confirming = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    if (asking && pc != null && e != null) SupportSheet(state, pc, kind, e.name) {
        asking = false
        state.supportStatus(pc, kind) { status = it }
    }
}

/**
 * Every version of the engine on the PC in one list: the ones found outside Po (never changed by
 * it) and the ones Po installed in its folder; the active one marked, the others one touch away.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VersionsOnPc(state: AppState, pc: String, kind: String, e: EngineRec, onSwitch: () -> Unit, onLocate: () -> Unit) {
    val po = LocalPo.current
    // Po's installs the engine's own list does not show (ComfyUI's), added as Po's.
    val extra = e.installs.filter { i -> e.versions.none { v -> v.path.contains(i.folder, ignoreCase = true) } }
    if (e.versions.isEmpty() && extra.isEmpty() && kind != "llama.cpp" && kind != "strata") return
    CutCard(engineColor(e.kind)) {
        Overline(stringResource(R.string.eg_versions))
        e.versions.forEach { v ->
            val own = e.installs.firstOrNull { v.path.contains(it.folder, ignoreCase = true) }
            VersionRow(
                versionLine(v.version), v.byPo, v.active, v.path,
                onUse = { onSwitch(); state.engineSelect(pc, kind, v.path) },
                onRemove = own?.takeIf { v.byPo && !it.active && !v.active }?.let { { state.engineRemove(pc, kind, it.folder) } },
            )
        }
        extra.forEach { i ->
            val inUse = i.active && (e.usesPo || kind == "strata" || kind == "comfyui")
            VersionRow(
                i.release, true, inUse, "${i.backend} · ${i.bytes / 1_048_576u} Mo",
                onUse = { onSwitch(); state.engineUse(pc, kind, i.folder) },
                onRemove = if (!i.active) ({ state.engineRemove(pc, kind, i.folder) }) else null,
            )
        }
        Text(stringResource(R.string.eg_versions_text), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        // Somewhere Po did not look: the user shows it, on the PC's folders.
        if (kind == "llama.cpp" || kind == "strata") ActionPill(stringResource(R.string.eg_locate), onClick = onLocate)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VersionRow(version: String, byPo: Boolean, active: Boolean, detail: String, onUse: () -> Unit, onRemove: (() -> Unit)?) {
    val po = LocalPo.current
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(version, fontWeight = FontWeight.SemiBold, color = if (active) po.ok else MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
            if (!active) ActionPill(stringResource(R.string.en_po_use), onClick = onUse)
            if (onRemove != null) {
                Spacer(Modifier.width(6.dp))
                ActionPill(stringResource(R.string.en_po_remove), color = MaterialTheme.colorScheme.error, onClick = onRemove)
            }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (active) VersionBadge(stringResource(R.string.vx_in_use), po.ok)
            VersionBadge(stringResource(if (byPo) R.string.vx_by_po else R.string.vx_untouched), if (byPo) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Text(detail, fontSize = 11.sp, fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

/** Its health checked on demand: what is right, what is not and why, and what would set it right. */
@Composable
private fun HealthChecks(state: AppState, pc: String, kind: String, e: EngineRec, status: uniffi.po_mobile.SupportStatusRec?, onInstall: () -> Unit, onAsk: () -> Unit) {
    val po = LocalPo.current
    var checks by remember(kind) { mutableStateOf<List<uniffi.po_mobile.HealthCheckRec>?>(null) }
    var checking by remember(kind) { mutableStateOf(false) }
    Overline(stringResource(R.string.eg_health_title))
    checks?.forEach { c ->
        Row(Modifier.padding(vertical = 3.dp), verticalAlignment = Alignment.Top) {
            Text(if (c.ok) "✓" else "✗", color = if (c.ok) po.ok else po.warn, fontWeight = FontWeight.Bold, modifier = Modifier.width(22.dp))
            Column(Modifier.weight(1f)) {
                Text(c.label, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                // A path reads as one, in the mono font, cut anywhere rather than at its first ":".
                val path = c.detail.length > 3 && c.detail[1] == ':' && (c.detail[2] == '\\' || c.detail[2] == '/')
                Text(if (path) c.detail.replace("\\", "\\​") else c.detail, fontSize = if (path) 11.sp else 12.sp, fontFamily = if (path) FontFamily.Monospace else null, color = MaterialTheme.colorScheme.onSurfaceVariant)
                val fix = c.fix
                when {
                    fix == "install" -> ActionPill(stringResource(R.string.eg_fix_install, e.certified ?: ""), on = true, color = po.ok, onClick = onInstall)
                    fix != null && fix.startsWith("use:") -> ActionPill(stringResource(R.string.eg_fix_use), on = true, color = po.ok) { state.engineUse(pc, kind, fix.removePrefix("use:")); checks = null }
                    fix == "support" && status?.issue == null -> ActionPill(stringResource(R.string.sp_ask), color = po.warn, onClick = onAsk)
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

/**
 * Every version of the engine its makers published: searched, sorted (newest or oldest first),
 * the stable ones only if asked; each said checked by Po, a pre-release, installed, in use. One
 * installed is used again; another is installed (confirmed, its risk said when Po did not check it).
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun ReleasesSheet(state: AppState, pc: String, kind: String, e: EngineRec, onUse: (String) -> Unit, onInstall: (String) -> Unit, onClose: () -> Unit) {
    val po = LocalPo.current
    var releases by remember { mutableStateOf<List<EngineReleaseRec>?>(null) }
    var failed by remember { mutableStateOf(false) }
    var query by remember { mutableStateOf("") }
    var oldestFirst by remember { mutableStateOf(false) }
    var stableOnly by remember { mutableStateOf(false) }
    var asked by remember { mutableStateOf<EngineReleaseRec?>(null) }
    LaunchedEffect(pc, kind) { state.engineReleases(pc, kind) { releases = it; failed = it == null } }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.vx_choose) + " · " + e.name, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(), singleLine = true, placeholder = { Text(stringResource(R.string.vx_search), fontSize = 13.sp) }, leadingIcon = { Icon(Icons.Default.Search, null) })
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                ActionPill(stringResource(if (oldestFirst) R.string.vx_oldest_first else R.string.vx_newest_first), on = true) { oldestFirst = !oldestFirst }
                ActionPill(stringResource(R.string.vx_stable_only), on = stableOnly) { stableOnly = !stableOnly }
            }
            val list = releases
            when {
                list == null && !failed -> Row(Modifier.padding(vertical = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    Spacer(Modifier.width(10.dp))
                    Text(stringResource(R.string.vx_loading), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                list == null -> Text(stringResource(R.string.vx_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                else -> {
                    val words = query.lowercase().split(' ').filter { it.isNotBlank() }
                    val shown = list.filter { r -> (!stableOnly || !r.prerelease) && words.all { w -> r.tag.lowercase().contains(w) || r.date.contains(w) } }
                        .let { if (oldestFirst) it.sortedBy { r -> r.date } else it.sortedByDescending { r -> r.date } }
                    if (shown.isEmpty()) Text(stringResource(R.string.vx_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    LazyColumn(Modifier.heightIn(max = 520.dp)) {
                        items(shown, key = { it.tag }) { r ->
                            // Po's own copy is "in use" only while the engine runs from it, not
                            // while a version installed outside Po is the one in use.
                            val inUse = r.active && activeIsPo(e)
                            Column(
                                Modifier.fillMaxWidth().clickable(enabled = !inUse) { asked = r }.padding(vertical = 9.dp),
                                verticalArrangement = Arrangement.spacedBy(3.dp),
                            ) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(r.tag, fontWeight = FontWeight.SemiBold, fontSize = 15.sp, color = if (inUse) po.ok else MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
                                    Text(r.date, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    if (inUse) VersionBadge(stringResource(R.string.vx_in_use), po.ok)
                                    else if (r.active) VersionBadge(stringResource(R.string.vx_po_copy), MaterialTheme.colorScheme.primary)
                                    if (r.checked) VersionBadge(stringResource(R.string.vx_checked), po.ok)
                                    if (r.installed && !r.active) VersionBadge(stringResource(R.string.vx_installed), MaterialTheme.colorScheme.primary)
                                    if (r.prerelease) VersionBadge(stringResource(R.string.vx_prerelease), po.warn)
                                }
                            }
                        }
                    }
                }
            }
            Spacer(Modifier.size(12.dp))
        }
    }
    asked?.let { r ->
        val folder = e.installs.firstOrNull { it.release.trimStart('v') == r.tag.trimStart('v') || it.build == r.tag }?.folder
        AlertDialog(
            onDismissRequest = { asked = null },
            title = { Text(stringResource(if (r.installed && folder != null) R.string.vx_use_title else R.string.vx_install_title, r.tag)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(if (r.installed && folder != null) R.string.vx_use_text else R.string.vx_install_text), fontSize = 14.sp)
                    if (!r.checked) Text(stringResource(R.string.vx_install_untested, e.certified ?: "-"), fontSize = 13.sp, color = po.warn)
                }
            },
            confirmButton = {
                TextButton(onClick = { asked = null; if (r.installed && folder != null) onUse(folder) else onInstall(r.tag) }) {
                    Text(stringResource(if (r.installed && folder != null) R.string.en_po_use else R.string.vx_install))
                }
            },
            dismissButton = { TextButton(onClick = { asked = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
