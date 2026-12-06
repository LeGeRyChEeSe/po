package dev.po.remote.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.po.remote.AppState
import dev.po.remote.R
import kotlinx.coroutines.delay
import uniffi.po_mobile.LabsContributionRec
import uniffi.po_mobile.LabsRec

/** What a card of Po Labs stands for. */
private enum class IdeaKind { Trial, Parked, Review, Request, Done }

/** An idea of Po Labs as a card shows it: what it is, where it stands, what can be done. */
private data class Idea(
    val key: String,
    val kind: IdeaKind,
    val id: UInt?,
    val title: String,
    val status: String,
    val date: String,
    val detail: String = "",
    val revisions: List<String> = emptyList(),
    val sessions: List<String> = emptyList(),
    val head: String? = null,
    val contribution: LabsContributionRec? = null,
    val place: Int = 0,
    val current: Boolean = false,
    val canWait: Boolean = false,
)

private fun ideas(labs: LabsRec): Triple<List<Idea>, List<Idea>, List<Idea>> {
    val toTest = buildList {
        labs.trial?.takeIf { it.awaitingVerdict || it.revisions.isNotEmpty() }?.let { t ->
            add(Idea("trial", IdeaKind.Trial, t.ids.firstOrNull(), t.summary, if (t.awaitingVerdict) "trial" else "revising", "", t.testPlan, t.revisions, canWait = t.canWait))
        }
        labs.parked.forEach { p -> add(Idea("parked:${p.head}", IdeaKind.Parked, p.ids.firstOrNull(), p.summary, "later", p.date, p.testPlan, head = p.head)) }
        labs.review.forEach { c -> add(Idea("review:${c.id}", IdeaKind.Review, c.id, c.title, "review", "", c.userSummary, contribution = c)) }
    }
    val line = labs.requests.mapIndexed { i, r ->
        Idea("request:${r.id}", IdeaKind.Request, r.id, r.summary, r.status, r.date, sessions = r.sessions, place = i + 1, current = labs.current == r.id)
    }
    val done = labs.history.map { r -> Idea("done:${r.id}", IdeaKind.Done, r.id, r.summary, r.status, r.date, sessions = r.sessions) }
    return Triple(toTest, line, done)
}

/** An action of a card: its words, whether it is the main one, what it does. */
private data class IdeaAction(val label: String, val main: Boolean, val run: () -> Unit)

/**
 * Po Labs as a page of its own: where it stands and its controls on top, then every idea as a
 * card of a grid - to test, in line, done - each with the actions its state allows; a touch on a
 * card opens it large, with its details and all its actions.
 */
@Composable
internal fun LabsPage(state: AppState) {
    val overview = state.labsOverview
    val labs = overview?.state
    var opened by remember { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf<Idea?>(null) }
    var adjusting by remember { mutableStateOf(false) }
    var sharing by remember { mutableStateOf<LabsContributionRec?>(null) }
    var adding by remember { mutableStateOf(false) }
    // Now (its state, what to test), the notebook, what was done: a tab each.
    var tab by remember { mutableStateOf(0) }
    LaunchedEffect(Unit) {
        state.refreshLabs()
        while (true) {
            delay(4000)
            state.refreshLabs(quiet = true)
        }
    }
    BackHandler { if (opened != null) opened = null else state.back() }

    fun actions(idea: Idea): List<IdeaAction> {
        val pc = state.labsPc
        val id = idea.id
        return when (idea.kind) {
            IdeaKind.Trial -> buildList {
                if (idea.status == "trial") {
                    if (pc != null) add(IdeaAction(state.str(R.string.labs_test), true) { state.labsTest(pc) })
                    add(IdeaAction(state.str(R.string.lb_validate), true) { state.labsAct("keep") })
                    add(IdeaAction(state.str(R.string.labs_undo), false) { state.labsAct("undo") })
                    add(IdeaAction(state.str(R.string.labs_adjust), false) { adjusting = true })
                    add(IdeaAction(state.str(if (idea.canWait) R.string.labs_park else R.string.labs_later), false) { state.labsAct(if (idea.canWait) "park" else "later") })
                }
            }
            IdeaKind.Parked -> listOf(
                IdeaAction(state.str(R.string.labs_test), true) { state.labsTestParked(idea.head!!) },
                IdeaAction(state.str(R.string.labs_resume_trial), false) { state.labsAct("parked_resume", text = idea.head) },
                IdeaAction(state.str(R.string.lb_remove), false) { state.labsAct("parked_drop", text = idea.head) },
            )
            IdeaKind.Review -> listOf(
                IdeaAction(state.str(R.string.labs_share), true) { sharing = idea.contribution },
                IdeaAction(state.str(R.string.labs_later), false) { state.labsAct("contribution_later", id) },
                IdeaAction(state.str(R.string.lb_remove), false) { state.labsAct("contribution_delete", id) },
            )
            IdeaKind.Request -> buildList {
                if (idea.current && overview?.live != null) add(IdeaAction(state.str(R.string.labs_watch), true) { state.openLabsSession(overview.live!!) })
                if (idea.status == "held") {
                    add(IdeaAction(state.str(R.string.lb_unhold), true) { state.labsAct("unhold", id) })
                } else if (!idea.current) {
                    // Done next: first in line, and Po Labs started if it rests.
                    add(IdeaAction(state.str(R.string.lb_implement), true) {
                        state.labsAct("first", id)
                        if (labs?.state == "idle") state.labsAct("launch")
                    })
                    add(IdeaAction(state.str(R.string.lb_hold), false) { state.labsAct("hold", id) })
                }
                add(IdeaAction(state.str(R.string.lb_edit), false) { editing = idea })
                if (idea.place > 1) add(IdeaAction(state.str(R.string.lb_up), false) { state.labsAct("move", id, (idea.place - 2).toString()) })
                if (!idea.current) add(IdeaAction(state.str(R.string.lb_remove), false) { state.labsAct("drop", id) })
            }
            IdeaKind.Done -> idea.sessions.lastOrNull()?.let { last -> listOf(IdeaAction(state.str(R.string.lb_read), true) { state.openLabsSession(last) }) } ?: emptyList()
        }
    }

    Ground {
        Box(Modifier.fillMaxSize()) {
            DotSky()
            Column(Modifier.fillMaxSize().statusBarsPadding()) {
                PageTop("Po Labs", onBack = { state.back() }) {
                    IconButton(onClick = { state.refreshLabs() }) { Icon(Icons.Default.Refresh, stringResource(R.string.refresh)) }
                }
                if (labs == null) {
                    Box(Modifier.fillMaxWidth().heightIn(min = 200.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp) }
                    return@Column
                }
                val (toTest, line, done) = ideas(labs)
                LazyVerticalGrid(
                    columns = GridCells.Adaptive(minSize = 160.dp),
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 32.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    when (tab) {
                        // Now: what Po Labs does, what waits to be tested, a new request.
                        0 -> {
                            item(span = { GridItemSpan(maxLineSpan) }, key = "state") { LabsStateCard(state, labs, overview) }
                            item(span = { GridItemSpan(maxLineSpan) }, key = "add") {
                                ActionPill("+ " + stringResource(R.string.lb_new), on = true, color = labsColor()) { adding = true }
                            }
                            if (toTest.isNotEmpty()) {
                                item(span = { GridItemSpan(maxLineSpan) }, key = "h-test") { Overline(stringResource(R.string.lb_to_test), labsColor(), Modifier.padding(top = 8.dp)) }
                                items(toTest, key = { it.key }) { idea -> IdeaCard(idea, actions(idea)) { opened = idea.key } }
                            }
                        }
                        // The notebook: the requests in the order they will be done.
                        1 -> {
                            item(span = { GridItemSpan(maxLineSpan) }, key = "add-line") {
                                ActionPill("+ " + stringResource(R.string.lb_new), on = true, color = labsColor()) { adding = true }
                            }
                            if (line.isEmpty()) item(span = { GridItemSpan(maxLineSpan) }, key = "empty") {
                                Text(stringResource(R.string.labs_notebook_empty), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            items(line, key = { it.key }) { idea -> IdeaCard(idea, actions(idea)) { opened = idea.key } }
                        }
                        // What was done and kept.
                        else -> {
                            if (done.isEmpty()) item(span = { GridItemSpan(maxLineSpan) }, key = "none-done") {
                                Text(stringResource(R.string.lb_done_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            items(done.take(60), key = { it.key }) { idea -> IdeaCard(idea, actions(idea)) { opened = idea.key } }
                        }
                    }
                }
                BottomTabs(
                    listOf(
                        stringResource(R.string.lb_tab_now, toTest.size) to PoIcons.Flask,
                        stringResource(R.string.lb_tab_line, line.size) to PoIcons.File,
                        stringResource(R.string.lb_tab_done, labs.done.toInt()) to PoIcons.Bench,
                    ),
                    tab,
                ) { tab = it }
                // The card opened large: its details and every action.
                val all = toTest + line + done
                all.firstOrNull { it.key == opened }?.let { idea -> IdeaDetail(idea, actions(idea)) { opened = null } }
            }
        }
    }

    if (adding) TextAsk(stringResource(R.string.lb_new), stringResource(R.string.labs_add_hint), "", onCancel = { adding = false }) { state.labsAct("add", text = it); adding = false }
    editing?.let { idea ->
        TextAsk(stringResource(R.string.lb_edit_title), "", idea.title, onCancel = { editing = null }) { state.labsAct("edit", idea.id, it); editing = null }
    }
    if (adjusting) TextAsk(stringResource(R.string.labs_adjust), stringResource(R.string.labs_adjust_hint), "", onCancel = { adjusting = false }) { state.labsAct("adjust", text = it); adjusting = false }
    sharing?.let { c ->
        AlertDialog(
            onDismissRequest = { sharing = null },
            title = { Text(stringResource(R.string.labs_share_title)) },
            text = { Text(stringResource(R.string.labs_share_text, c.title)) },
            confirmButton = { TextButton(onClick = { state.labsAct("share", c.id); sharing = null }) { Text(stringResource(R.string.labs_share)) } },
            dismissButton = { TextButton(onClick = { sharing = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

private fun AppState.str(id: Int): String = appString(id)

/** Where Po Labs stands, what it works on, and its controls. */
@Composable
private fun LabsStateCard(state: AppState, labs: LabsRec, overview: uniffi.po_mobile.LabsOverviewRec?) {
    CutCard(labsColor()) {
        Overline(stringResource(R.string.lb_now), labsColor())
        Text(labsStateLine(labs), fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
        labs.task?.takeIf { it.isNotBlank() }?.let { Text(it, fontSize = 13.sp) }
        labs.activity?.takeIf { it.isNotBlank() && labs.state in setOf("working", "front", "busy") }?.let {
            Text(it, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        labs.failed?.let { Text(stringResource(R.string.labs_failed, it), fontSize = 12.sp, color = MaterialTheme.colorScheme.error) }
        FlowRow(Modifier.padding(top = 4.dp), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            when (labs.state) {
                "working" -> {
                    ActionPill(stringResource(R.string.labs_take_hand), on = true, color = labsColor()) { state.labsAct("take_hand") }
                    ActionPill(stringResource(R.string.pause)) { state.labsAct("pause") }
                }
                "front" -> {
                    ActionPill(stringResource(R.string.pause)) { state.labsAct("pause") }
                    ActionPill(stringResource(R.string.labs_stop)) { state.labsAct("stop") }
                }
                "paused" -> ActionPill(stringResource(R.string.resume), on = true, color = labsColor()) { state.labsAct("resume") }
                "idle" -> if (labs.requests.isNotEmpty()) ActionPill(stringResource(R.string.labs_launch), on = true, color = labsColor()) { state.labsAct("launch") }
                else -> {}
            }
            if (overview?.live != null && labs.state in setOf("working", "front", "paused")) {
                ActionPill(stringResource(R.string.labs_watch)) { state.openLabsSession(overview.live!!) }
            }
        }
        if (overview != null && overview.holder == null && overview.enabled) {
            Hint(stringResource(R.string.labs_no_holder_short), stringResource(R.string.labs_no_holder))
        }
    }
}

@Composable
private fun labsStateLine(labs: LabsRec): String = when (labs.state) {
    "working" -> stringResource(R.string.labs_state_working)
    "front" -> stringResource(R.string.labs_state_front)
    "paused" -> stringResource(R.string.labs_state_paused)
    "busy" -> stringResource(R.string.labs_state_busy)
    "elsewhere" -> stringResource(R.string.labs_state_elsewhere, labs.elsewhere.orEmpty())
    else -> when (labs.ask) {
        "verdict" -> stringResource(R.string.labs_ask_verdict)
        "requests" -> stringResource(R.string.labs_ask_requests, labs.requests.size)
        "share" -> stringResource(R.string.labs_ask_share)
        "adjust", "draft" -> stringResource(R.string.labs_ask_adjust)
        else -> stringResource(R.string.labs_state_idle)
    }
}

/** A state's words and colour. */
@Composable
private fun statusOf(idea: Idea): Pair<String, Color> {
    val po = LocalPo.current
    return when {
        idea.current -> stringResource(R.string.lb_current) to labsColor()
        else -> when (idea.status) {
            "trial" -> stringResource(R.string.lb_status_trial) to po.warn
            "revising" -> stringResource(R.string.lb_status_revising) to labsColor()
            "later" -> stringResource(R.string.labs_status_later) to po.warn
            "review" -> stringResource(R.string.lb_status_review) to po.warn
            "held" -> stringResource(R.string.labs_status_held) to MaterialTheme.colorScheme.onSurfaceVariant
            "done" -> stringResource(R.string.labs_status_done) to po.ok
            "refused" -> stringResource(R.string.labs_status_refused) to MaterialTheme.colorScheme.error
            "dropped" -> stringResource(R.string.labs_status_dropped) to MaterialTheme.colorScheme.onSurfaceVariant
            else -> stringResource(R.string.labs_status_pending) to MaterialTheme.colorScheme.primary
        }
    }
}

/** A card of the grid: its state, what it is, its two first actions. */
@Composable
private fun IdeaCard(idea: Idea, actions: List<IdeaAction>, onOpen: () -> Unit) {
    val (label, color) = statusOf(idea)
    CutCard(color, modifier = Modifier.heightIn(min = 150.dp), onClick = onOpen) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Overline(label, color, Modifier.weight(1f))
            idea.id?.let { Text("#$it", fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        Text(idea.title, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 4, overflow = TextOverflow.Ellipsis)
        if (actions.isNotEmpty()) {
            FlowRow(Modifier.padding(top = 4.dp), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                actions.take(2).forEach { a -> ActionPill(a.label, on = a.main, color = color) { a.run() } }
            }
        }
    }
}

/** A card opened large: everything about the idea, and all its actions. */
@Composable
private fun IdeaDetail(idea: Idea, actions: List<IdeaAction>, onClose: () -> Unit) {
    val (label, color) = statusOf(idea)
    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Box(Modifier.fillMaxWidth().padding(16.dp).navigationBarsPadding()) {
            CutCard(color, background = MaterialTheme.colorScheme.surfaceContainerHigh) {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Overline(label, color, Modifier.weight(1f))
                        idea.id?.let { Text("#$it", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                    }
                    Text(idea.title, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                    if (idea.date.isNotBlank()) Text(idea.date, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (idea.detail.isNotBlank()) {
                        Overline(stringResource(if (idea.kind == IdeaKind.Review) R.string.lb_summary else R.string.lb_test_plan))
                        Text(idea.detail, fontSize = 14.sp)
                    }
                    if (idea.revisions.isNotEmpty()) {
                        Overline(stringResource(R.string.lb_revisions))
                        idea.revisions.forEach { Text("→ $it", fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                    }
                    if (idea.sessions.isNotEmpty()) Text(stringResource(R.string.lb_sessions, idea.sessions.size), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        actions.forEach { a -> ActionPill(a.label, on = a.main, color = color) { a.run(); onClose() } }
                    }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) { TextButton(onClick = onClose) { Text(stringResource(R.string.close)) } }
                }
            }
        }
    }
}

/** A text to write: a new idea, an idea rewritten, a remark on a change. */
@Composable
private fun TextAsk(title: String, hint: String, initial: String, onCancel: () -> Unit, onSend: (String) -> Unit) {
    var text by remember { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(title) },
        text = { OutlinedTextField(text, { text = it }, modifier = Modifier.fillMaxWidth().heightIn(min = 120.dp), placeholder = { if (hint.isNotEmpty()) Text(hint) }) },
        confirmButton = { TextButton(enabled = text.isNotBlank(), onClick = { onSend(text.trim()) }) { Text(stringResource(R.string.lb_save)) } },
        dismissButton = { TextButton(onClick = onCancel) { Text(stringResource(R.string.cancel)) } },
    )
}
