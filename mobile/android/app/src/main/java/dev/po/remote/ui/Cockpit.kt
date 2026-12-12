package dev.po.remote.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import dev.po.remote.Screen
import kotlinx.coroutines.delay
import uniffi.po_mobile.InputRec
import uniffi.po_mobile.LabsRec
import uniffi.po_mobile.SessionRec

/**
 * The cockpit, Po's home: what waits for the user first (largest, answerable here), then what
 * works (sessions, Po Labs and the step it is at), then the PC in a row of gauges, then the recent
 * conversations. Nothing explains itself: each card says one thing.
 */
@Composable
fun CockpitScreen(state: AppState) {
    val pc = state.pcs.firstOrNull { it.reachable }
    var labsOpen by remember { mutableStateOf(false) }
    // Now (what is open, waits, works), then every conversation: a tab each.
    var tab by remember { mutableStateOf(0) }
    LaunchedEffect(Unit) {
        state.refresh()
        // While no PC answers, the list is read again - each time a read of the account's
        // directory on GitHub: 5 s at first, then less and less often (up to a minute), back to
        // 5 s once a PC answered.
        var wait = 5000L
        while (true) {
            delay(wait)
            if (state.pcs.none { it.reachable }) {
                state.refresh()
                wait = (wait * 2).coerceAtMost(60_000L)
            } else {
                wait = 5000L
            }
        }
    }
    LaunchedEffect(pc?.id) {
        val id = pc?.id ?: return@LaunchedEffect
        // A PC with no model yet: the first start opens, once.
        state.offerWelcome(id)
        state.followCockpit(id)
    }
    // An optimization under way on the PC: shown here, followed, its page a touch away.
    LaunchedEffect(pc?.id) {
        val id = pc?.id ?: return@LaunchedEffect
        while (true) {
            state.loadOptimize(id)
            delay(if (state.optimizeFor(id)?.running == true) 3000 else 30000)
        }
    }

    val live = state.allSessions.filter { it.live }
    val waiting = live.filter { it.approval != null || it.question != null }
    // Every other open session, those at work first: each its own card, at the top.
    val open = live.filter { it.approval == null && it.question == null }.sortedByDescending { it.busy || it.loading }
    val past = state.allSessions.filter { !it.live }
    val labs = state.labsOverview
    val labsVerdict = labs?.state?.trial?.awaitingVerdict == true

    Ground {
    Box(Modifier.fillMaxSize()) {
        DotSky()
        Column(Modifier.fillMaxSize().statusBarsPadding()) {
            // The top row: the menu (a tap, or a finger dragged to the right on this row).
            Row(
                Modifier.fillMaxWidth()
                    .pointerInput(Unit) { detectHorizontalDragGestures { _, dx -> if (dx > 18) state.menuOpen = true } }
                    .padding(start = 6.dp, end = 16.dp, top = 6.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(48.dp).clip(CircleShape).clickable { state.menuOpen = true }, contentAlignment = Alignment.Center) {
                    Icon(Icons.Default.Menu, stringResource(R.string.menu))
                }
                Row(Modifier.clip(RoundedCornerShape(12.dp)).clickable { state.home() }.padding(end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Mascot(26.dp)
                    Spacer(Modifier.width(8.dp))
                    Text("Po", fontSize = 22.sp, fontWeight = FontWeight.Bold)
                }
                Spacer(Modifier.weight(1f))
                if (pc != null) {
                    LiveDot(LocalPo.current.ok, 8.dp, alive = false)
                    Spacer(Modifier.width(6.dp))
                    Text(pc.name, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                // The finer settings, one discreet touch away.
                Box(Modifier.padding(start = 4.dp).size(44.dp).clip(CircleShape).clickable { state.go(Screen.Settings) }, contentAlignment = Alignment.Center) {
                    Icon(Icons.Default.Settings, stringResource(R.string.settings), Modifier.size(22.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            // A session opened or one waiting for the user: the list back at its top, where they are.
            val nowList = androidx.compose.foundation.lazy.rememberLazyListState()
            val pastList = androidx.compose.foundation.lazy.rememberLazyListState()
            LaunchedEffect(live.size, waiting.size) { if (tab == 0) nowList.scrollToItem(0) }
            val listState = if (tab == 0) nowList else pastList
            LazyColumn(
                Modifier.weight(1f),
                state = listState,
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 96.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (tab == 1) {
                    // The open ones first, live: a conversation under way is looked for here too.
                    items(waiting, key = { "lw" + it.key }) { s -> WaitingCard(state, pc?.id, s) }
                    items(open, key = { "lo" + it.key }) { s -> SessionCard(state, pc?.id, s) }
                    // Every conversation kept on the PC, the latest first: a touch takes it up.
                    if (past.isEmpty() && live.isEmpty()) item { Text(stringResource(R.string.cp_no_conversation), color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 16.dp)) }
                    items(past.take(80), key = { "r" + it.key }) { s ->
                        CutCard(MaterialTheme.colorScheme.outlineVariant, onClick = { pc?.let { state.openConversation(it.id, s.key) } }) {
                            Text(s.title.ifBlank { stringResource(R.string.untitled) }, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            Text(listOf(projectName(s.project), s.modelLabel, localTime(s.updated)).filter { it.isNotBlank() }.joinToString(" · "), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    return@LazyColumn
                }
                state.appUpdate?.let { update -> item(key = "update") { UpdateCard(state, update.version) } }
                if (pc == null) {
                    item { Text(state.pcsError ?: stringResource(R.string.no_pc), color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 24.dp)) }
                }
                // 1. The open sessions, first: one card each - those waiting for the user (answered
                // here), then the others, at work or idle, wherever they were opened.
                if (live.isNotEmpty()) {
                    item { Overline(stringResource(R.string.cp_open_sessions, live.size), if (waiting.isNotEmpty()) LocalPo.current.warn else MaterialTheme.colorScheme.primary) }
                }
                items(waiting, key = { "w" + it.key }) { s -> WaitingCard(state, pc?.id, s) }
                items(open, key = { "o" + it.key }) { s -> SessionCard(state, pc?.id, s) }
                if (labsVerdict) {
                    item { Overline(stringResource(R.string.cp_for_you), LocalPo.current.warn, Modifier.padding(top = 8.dp)) }
                }
                if (labsVerdict && labs != null) {
                    item(key = "labs-verdict") {
                        CutCard(LocalPo.current.warn, onClick = { state.go(Screen.Labs) }) {
                            Overline("Po Labs", labsColor())
                            Text(labs.state.trial?.summary.orEmpty(), maxLines = 3, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
                            Text(stringResource(R.string.cp_labs_verdict), color = LocalPo.current.warn, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                        }
                    }
                }
                // The model: what runs, a load under way, or the default one a touch away.
                if (pc != null) item(key = "model") { CockpitModelCard(state, pc.id) }
                // The Studio: a generation under way, or the last one's media a touch away.
                val generation = state.cockpitStudio
                if (pc != null && generation != null) {
                    val pcId = pc.id
                    item(key = "studio") { StudioCockpitCard(state, pcId, generation) }
                }
                val running = pc?.let { state.optimizeFor(it.id) }?.takeIf { it.running }
                if (pc != null && running != null) {
                    val o = running
                    val pcId = pc.id
                    item(key = "optimize") {
                        CutCard(MaterialTheme.colorScheme.primary, onClick = { state.go(Screen.Optimize(pcId, o.model, o.model)) }) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                LiveDot(MaterialTheme.colorScheme.primary)
                                Spacer(Modifier.width(10.dp))
                                Text(stringResource(R.string.op_cockpit, o.model), fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                            }
                            Text(stringResource(R.string.op_running, o.done.toInt(), o.total.toInt()) + (o.current?.let { " · $it" } ?: ""), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
                // 2. Po Labs at work.
                if (labs?.state?.state in setOf("working", "front", "busy")) {
                    item { Overline(stringResource(R.string.cp_working), modifier = Modifier.padding(top = 8.dp)) }
                }
                // Waiting for a verdict, Po Labs is already at the top: no second card for it.
                if (labs != null && !labsVerdict && (labs.enabled || labs.state.requests.isNotEmpty())) {
                    item(key = "labs") { LabsCockpitCard(labs.state) { state.go(Screen.Labs) } }
                }
                // 3. The PC.
                state.usage?.let { used ->
                    item(key = "pc") {
                        CutCard(MaterialTheme.colorScheme.outline, onClick = { state.openHardware(pc?.id) }) {
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                                used.gpus.forEach { g ->
                                    val total = g.vramTotalMib.toFloat().coerceAtLeast(1f)
                                    Gauge(shortGpu(g.name), g.vramUsedMib.toFloat() / total, g.percent / 100f, g.temperatureC?.toInt())
                                }
                                Gauge("RAM", used.ramUsedMib.toFloat() / used.ramTotalMib.toFloat().coerceAtLeast(1f), null, null)
                                Gauge("CPU", used.cpuPercent / 100f, null, null)
                            }
                        }
                    }
                }
            }
            BottomTabs(
                listOf(
                    stringResource(R.string.cp_tab_now) to PoIcons.Auto,
                    stringResource(R.string.cp_tab_conversations, past.size) to PoIcons.File,
                ),
                tab,
            ) { tab = it }
        }
        // A new conversation, under the thumb: in a project chosen from the list. One call to act
        // per screen: while no model runs, starting it is that call (its card), this one steps back.
        val modelIdle = pc != null && state.usage?.models.isNullOrEmpty() && state.usage?.load == null
        Surface(
            Modifier.align(Alignment.BottomEnd).navigationBarsPadding().padding(end = 20.dp, bottom = 92.dp).clip(RoundedCornerShape(28.dp)).clickable { state.go(Screen.Projects) },
            color = if (modelIdle) MaterialTheme.colorScheme.surfaceContainerHigh else MaterialTheme.colorScheme.primary,
            border = if (modelIdle) androidx.compose.foundation.BorderStroke(1.dp, MaterialTheme.colorScheme.primary) else null,
            shadowElevation = if (modelIdle) 2.dp else 6.dp,
        ) {
            Text(stringResource(R.string.cp_new), Modifier.padding(horizontal = 22.dp, vertical = 16.dp), color = if (modelIdle) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onPrimary, fontWeight = FontWeight.SemiBold)
        }
    }
    }
    val overview = state.labsOverview

}

/** "D:\Projets\comfyui" is "comfyui"; a folder of another machine is named as the PC names it, not by its anchor. */
internal fun projectName(path: String): String {
    // A test of a change of Po Labs runs in a folder of its own: named for what it is.
    if (path.replace('\\', '/').lowercase().contains("/po/labs/trials/")) return "Po Labs · test"
    return ProjectNames.known[path.trimEnd('\\', '/').lowercase()] ?: path.trimEnd('\\', '/').substringAfterLast('\\').substringAfterLast('/')
}

/** The names the PC gives its projects, by folder (filled each time the projects are read). */
internal object ProjectNames {
    val known = java.util.concurrent.ConcurrentHashMap<String, String>()
}

/**
 * An open session: its title, where it runs (a terminal of the PC or the phone), its project and
 * model, and what it does now - writing (and how fast), loading its model, or waiting for a
 * message. A touch opens it.
 */
@Composable
private fun SessionCard(state: AppState, pc: String?, s: SessionRec) {
    val po = LocalPo.current
    val working = s.busy || s.loading
    val color = if (working) MaterialTheme.colorScheme.primary else po.ok
    CutCard(color, onClick = { pc?.let { state.openConversation(it, s.key) } }) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            LiveDot(color, alive = working)
            Spacer(Modifier.width(10.dp))
            Text(s.title.ifBlank { stringResource(R.string.untitled) }, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            Spacer(Modifier.width(8.dp))
            Text(stringResource(if (s.headless) R.string.cp_s_phone else R.string.cp_s_terminal), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Text(listOf(projectName(s.project), s.modelLabel).filter { it.isNotBlank() }.joinToString(" · "), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            when {
                s.loading -> stringResource(R.string.cp_s_loading)
                s.busy && s.tokS > 0u -> stringResource(R.string.cp_s_busy_speed, s.tokS.toInt())
                s.busy -> stringResource(R.string.cp_s_busy)
                else -> stringResource(R.string.cp_s_idle)
            },
            fontSize = 13.sp, color = color, fontWeight = FontWeight.SemiBold,
        )
    }
}

/** A session waiting for the user: an approval answered here, or a question opened. */
@Composable
private fun WaitingCard(state: AppState, pc: String?, s: SessionRec) {
    val warn = LocalPo.current.warn
    // A card that just appeared ignores taps for a moment: no "yes" by accident.
    var armed by remember(s.approval?.id, s.question?.id) { mutableStateOf(false) }
    LaunchedEffect(s.approval?.id, s.question?.id) {
        delay(600)
        armed = true
    }
    CutCard(warn, onClick = { pc?.let { state.openConversation(it, s.key) } }) {
        Text(s.title.ifBlank { projectName(s.project) }, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        val approval = s.approval
        val question = s.question
        if (approval != null) {
            // What it wants to do, then on what.
            Text(approval.tool.replaceFirstChar { it.uppercase() }, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (approval.summary.isNotBlank()) {
                Text(approval.summary, fontSize = 13.sp, fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.padding(top = 4.dp)) {
                Choice(stringResource(R.string.deny), MaterialTheme.colorScheme.surfaceContainerHighest, MaterialTheme.colorScheme.onSurface, Modifier.weight(1f)) {
                    if (armed && pc != null) state.answerIn(pc, s.key, InputRec.Approve(approval.id, false))
                }
                if (riskyAction(approval.tool, approval.summary)) {
                    HoldButton(stringResource(R.string.allow_hold), Modifier.weight(1f)) { if (pc != null) state.answerIn(pc, s.key, InputRec.Approve(approval.id, true)) }
                } else Choice(stringResource(R.string.allow), if (armed) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHighest, if (armed) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant, Modifier.weight(1f)) {
                    if (armed && pc != null) state.answerIn(pc, s.key, InputRec.Approve(approval.id, true))
                }
            }
        } else if (question != null) {
            Text(question.question, style = MaterialTheme.typography.titleMedium, maxLines = 4, overflow = TextOverflow.Ellipsis)
            Text(stringResource(R.string.cp_answer), color = warn, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
        }
    }
}

@Composable
private fun Choice(label: String, bg: Color, fg: Color, modifier: Modifier, onClick: () -> Unit) {
    Box(modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp)).background(bg).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        Text(label, color = fg, fontWeight = FontWeight.SemiBold)
    }
}

/**
 * The Studio's generation, whoever started it (a session, the Studio): while it runs, where it
 * stands (its strip, its details a touch away); once over, what it made - its picture, a touch
 * opens it in the Studio's player - or why it failed.
 */
@Composable
private fun StudioCockpitCard(state: AppState, pc: String, generation: uniffi.po_mobile.StudioLiveRec) {
    if (!generation.done) {
        FollowStudioLive(state, pc, true)
        val live = state.studioLive?.takeIf { it.job == generation.job && !it.done } ?: generation
        Column {
            Overline(stringResource(R.string.st_title), Tone.Running.color(), Modifier.padding(start = 12.dp, bottom = 2.dp))
            StudioLiveStrip(state, live)
        }
        return
    }
    val result = generation.result
    val failed = result == null
    val tone = if (failed) Tone.Broken else Tone.Done
    CutCard(tone.color(), onClick = { if (result != null) state.openStudioAt(result) else state.go(Screen.Studio) }) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (result != null) {
                var thumb by remember(result) { mutableStateOf<android.graphics.Bitmap?>(null) }
                LaunchedEffect(result) { state.studioThumb(pc, result) { thumb = it } }
                Box(Modifier.size(56.dp).clip(RoundedCornerShape(8.dp)), contentAlignment = Alignment.Center) {
                    thumb?.let { androidx.compose.foundation.Image(it.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = androidx.compose.ui.layout.ContentScale.Crop) }
                        ?: Icon(PoIcons.Studio, null, Modifier.size(24.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Spacer(Modifier.width(12.dp))
            }
            Column(Modifier.weight(1f)) {
                Overline(stringResource(if (failed) R.string.cp_studio_failed else R.string.cp_studio_done), tone.color())
                Text(generation.prompt, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                Text(
                    if (failed) generation.error.orEmpty() else result!!.substringAfterLast('\\').substringAfterLast('/'),
                    maxLines = if (failed) 3 else 1, overflow = TextOverflow.Ellipsis, fontSize = 12.sp,
                    color = if (failed) tone.color() else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        if (!failed) Text(stringResource(R.string.st_open_in_studio), color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
    }
}

/** Po Labs: what it works on and at which step, in one card. */
@Composable
private fun LabsCockpitCard(labs: LabsRec, onClick: () -> Unit) {
    val violet = labsColor()
    val working = labs.state in setOf("working", "front", "busy")
    CutCard(violet, onClick = onClick) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Overline("Po Labs", violet, Modifier.weight(1f))
            Text(
                when {
                    working -> stringResource(R.string.cp_labs_working)
                    labs.state == "paused" -> stringResource(R.string.cp_labs_paused)
                    else -> stringResource(R.string.cp_labs_idle)
                },
                fontSize = 12.sp, color = if (working) violet else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        val current = labs.requests.firstOrNull { it.id == labs.current } ?: labs.requests.firstOrNull()
        val trial = labs.trial
        Text(
            trial?.summary ?: current?.let { "#${it.id} · ${it.summary}" } ?: stringResource(R.string.labs_notebook_empty),
            maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge,
        )
        if (working || trial != null) StageTrack(labsStages(), labsStage(labs), violet, working)
        val waiting = labs.requests.size
        val later = labs.parked.size
        if (waiting + later > 0) {
            Text(stringResource(R.string.labs_home_counts, waiting, later), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun labsStages() = listOf(
    stringResource(R.string.cp_stage_read), stringResource(R.string.cp_stage_change), stringResource(R.string.cp_stage_build),
    stringResource(R.string.cp_stage_check), stringResource(R.string.cp_stage_try),
)

/** The step Po Labs is at, from what it does now. */
private fun labsStage(labs: LabsRec): Int {
    if (labs.trial?.awaitingVerdict == true) return 4
    val a = labs.activity.orEmpty().lowercase()
    return when {
        "po_apply" in a || "cargo build" in a || "gradle" in a -> 2
        "cargo test" in a || "cargo check" in a || "clippy" in a -> 3
        a.startsWith("edit") || a.startsWith("write") -> 1
        else -> 0
    }
}

/**
 * The side menu: three blocks that do not look alike - where to go (large tiles), the
 * conversations (a plain list with their state), and the settings (small, at the bottom). Opened by
 * the ☰ button or a finger dragged right on the top row; never from the screen's edge (Back).
 */
@Composable
internal fun SideMenu(state: AppState, open: Boolean, onClose: () -> Unit, onLabs: () -> Unit) {
    AnimatedVisibility(open, enter = fadeIn(), exit = fadeOut()) {
        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.5f)).clickable(onClick = onClose))
    }
    AnimatedVisibility(open, enter = slideInHorizontally { -it }, exit = slideOutHorizontally { -it }) {
        val pc = state.pcs.firstOrNull { it.reachable }
        Surface(
            Modifier.fillMaxHeight().fillMaxWidth(0.86f)
                .pointerInput(Unit) { detectHorizontalDragGestures { _, dx -> if (dx < -18) onClose() } },
            shape = RoundedCornerShape(topEnd = 24.dp, bottomEnd = 24.dp),
            color = MaterialTheme.colorScheme.surface,
        ) {
        Column(Modifier.statusBarsPadding().navigationBarsPadding().padding(16.dp)) {
            Row(Modifier.clip(RoundedCornerShape(12.dp)).clickable { onClose(); state.home() }.padding(end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Mascot(30.dp)
                Spacer(Modifier.width(10.dp))
                Text("Po", fontSize = 24.sp, fontWeight = FontWeight.Black)
            }
            Spacer(Modifier.height(16.dp))
            // Where to go: four tiles, each its own colour.
            val labs = state.labsOverview
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Tile(stringResource(R.string.cp_home), PoIcons.Auto, MaterialTheme.colorScheme.primary, Modifier.weight(1f)) { onClose(); state.home() }
                Tile(stringResource(R.string.cp_projects), PoIcons.File, MaterialTheme.colorScheme.tertiary, Modifier.weight(1f)) { onClose(); state.go(Screen.Projects) }
            }
            Spacer(Modifier.height(10.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Tile("Po Labs", PoIcons.Flask, labsColor(), Modifier.weight(1f), dot = labs?.state?.trial?.awaitingVerdict == true) { onLabs() }
                Tile(stringResource(R.string.cp_pc), PoIcons.Hardware, LocalPo.current.link, Modifier.weight(1f)) { onClose(); state.openHardware(pc?.id) }
            }
            Spacer(Modifier.height(10.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Tile(stringResource(R.string.st_title), PoIcons.Studio, MaterialTheme.colorScheme.onSurface, Modifier.weight(1f)) { onClose(); state.go(Screen.Studio) }
                Tile(stringResource(R.string.bn_title), PoIcons.Bench, MaterialTheme.colorScheme.secondary, Modifier.weight(1f)) { onClose(); state.go(Screen.Benches) }
            }
            // The conversations: a list, not tiles.
            Overline(stringResource(R.string.cp_conversations), modifier = Modifier.padding(top = 22.dp, bottom = 6.dp))
            LazyColumn(Modifier.weight(1f)) {
                items(state.allSessions.take(40), key = { it.key }) { s ->
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).clickable { onClose(); pc?.let { state.openConversation(it.id, s.key) } }.padding(vertical = 10.dp, horizontal = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        val dot = when {
                            s.approval != null || s.question != null -> LocalPo.current.warn
                            s.busy || s.loading -> MaterialTheme.colorScheme.primary
                            s.live -> LocalPo.current.ok
                            else -> MaterialTheme.colorScheme.outlineVariant
                        }
                        LiveDot(dot, 8.dp, alive = s.busy)
                        Spacer(Modifier.width(12.dp))
                        Column(Modifier.weight(1f)) {
                            Text(s.title.ifBlank { stringResource(R.string.untitled) }, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(projectName(s.project), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
            }
            // The settings: small, at the bottom.
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).clickable { onClose(); state.go(Screen.Settings) }.padding(vertical = 12.dp, horizontal = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Default.Settings, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.width(12.dp))
                Text(stringResource(R.string.settings), color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
                Text(state.account.orEmpty(), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            // The language, changed here at once.
            Row(Modifier.padding(start = 6.dp, top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.cp_language), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
                listOf(dev.po.remote.AppLanguage.FR to "FR", dev.po.remote.AppLanguage.EN to "EN").forEach { (lang, code) ->
                    val on = state.language == lang || (state.language == dev.po.remote.AppLanguage.SYSTEM && java.util.Locale.getDefault().language == lang.code)
                    Box(
                        Modifier.padding(start = 6.dp).clip(RoundedCornerShape(10.dp))
                            .background(if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHighest)
                            .clickable { state.chooseLanguage(lang) }.padding(horizontal = 12.dp, vertical = 6.dp),
                    ) { Text(code, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, color = if (on) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface) }
                }
            }
        }
        }
    }
}

@Composable
private fun Tile(label: String, icon: ImageVector, color: Color, modifier: Modifier, dot: Boolean = false, onClick: () -> Unit) {
    Box(modifier.height(84.dp).clip(RoundedCornerShape(18.dp)).background(color.copy(alpha = 0.14f)).clickable(onClick = onClick).padding(14.dp)) {
        Icon(icon, null, Modifier.size(24.dp), tint = color)
        if (dot) Box(Modifier.align(Alignment.TopEnd).size(9.dp).clip(CircleShape).background(LocalPo.current.warn))
        Text(label, Modifier.align(Alignment.BottomStart), fontWeight = FontWeight.SemiBold, maxLines = 1)
    }
}
