package dev.po.remote.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.InputRec
import uniffi.po_mobile.LabsContributionRec
import uniffi.po_mobile.LabsRec
import uniffi.po_mobile.LabsRequestRec

/** The id of Po Labs' card among the subagents: shown by its own chip, not as a subagent. */
internal const val LABS_VIEW = "po-labs"

/** Po Labs is doing something (working alongside, in front, or a long work). */
private fun LabsRec.active() = state == "working" || state == "front" || state == "busy"

/**
 * Po Labs at a glance, in the top bar: what it is doing (a turning ring, or paused), how many
 * requests wait, and a dot when it waits for the user. Nothing more: the sheet holds the rest.
 */
@Composable
internal fun LabsChip(labs: LabsRec, onClick: () -> Unit) {
    Surface(
        Modifier.padding(horizontal = 2.dp).clip(CircleShape).clickable(onClick = onClick),
        shape = CircleShape,
        color = MaterialTheme.colorScheme.tertiaryContainer,
    ) {
        Row(Modifier.padding(horizontal = 10.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            when {
                labs.active() -> CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 1.5.dp)
                labs.state == "paused" -> Icon(PoIcons.Pause, null, Modifier.size(14.dp), tint = LocalPo.current.warn)
                else -> Icon(PoIcons.Flask, null, Modifier.size(16.dp))
            }
            val waiting = labs.requests.size
            if (waiting > 0) {
                Spacer(Modifier.width(6.dp))
                Text("$waiting", style = MaterialTheme.typography.labelLarge)
            }
            // A dot when it waits for the user; red when its last run failed.
            if (labs.failed != null || labs.ask != null) {
                Spacer(Modifier.width(5.dp))
                val dot = if (labs.failed != null) MaterialTheme.colorScheme.error else PoColors.Amber
                Box(Modifier.size(7.dp).clip(CircleShape).background(dot))
            }
        }
    }
}

/** Everything Po Labs shows on the terminal, and its controls, in one sheet. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun LabsSheet(state: AppState, labs: LabsRec, onClose: () -> Unit, overview: uniffi.po_mobile.LabsOverviewRec? = null) {
    // From a session holding Po Labs, its actions go through that session; from the home screen
    // (overview), through the PC's service, which needs no session open.
    val pc = if (overview != null) state.labsPc else state.open?.first
    fun act(action: String, id: UInt? = null, text: String? = null) =
        if (overview != null) state.labsAct(action, id, text) else state.send(InputRec.Labs(action, id, text))
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var adjusting by remember { mutableStateOf(false) }
    var sharing by remember { mutableStateOf<LabsContributionRec?>(null) }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = sheet) {
        Column(
            Modifier.navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(PoIcons.Flask, null, Modifier.size(22.dp), tint = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.width(10.dp))
                Text("Po Labs", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            }
            // Where it stands, in one sentence, then what it works on and its last step.
            Text(stateLine(labs), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium)
            labs.failed?.let {
                Text(stringResource(R.string.labs_failed, it), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
            }
            labs.task?.takeIf { it.isNotBlank() }?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
            labs.activity?.takeIf { it.isNotBlank() && labs.active() }?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Controls(labs, ::act)
            // Po Labs' own session, followed live: the session holding Po Labs serves it.
            val liveKey = overview?.live ?: state.open?.second?.removePrefix("live:")?.takeIf { it.isNotEmpty() && it.all(Char::isDigit) }?.let { "labs:$it" }
            if (pc != null && liveKey != null && labs.state in setOf("working", "front", "paused")) {
                OutlinedButton(onClick = { onClose(); state.openConversation(pc, liveKey) }) { Text(stringResource(R.string.labs_watch)) }
            }
            if (overview != null && overview.holder == null && overview.enabled) {
                Text(stringResource(R.string.labs_no_holder), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }

            // What Po proposes now: the change on trial first.
            val trial = labs.trial
            if (trial != null && trial.awaitingVerdict) {
                Card {
                    Text(stringResource(R.string.labs_trial), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                    Text(trial.summary, style = MaterialTheme.typography.bodyMedium)
                    if (trial.testPlan.isNotBlank()) {
                        Text(trial.testPlan, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    if (adjusting) {
                        Composer(stringResource(R.string.labs_adjust_hint)) { act("adjust", text = it); adjusting = false }
                    } else {
                        // Tried apart, in a session of its own on the change's build: the user's Po
                        // is not touched until kept.
                        pc?.let { pc ->
                            Button(onClick = { onClose(); state.labsTest(pc) }) { Text(stringResource(R.string.labs_test)) }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = { act("keep") }) { Text(stringResource(R.string.labs_keep)) }
                            OutlinedButton(onClick = { act("undo") }) { Text(stringResource(R.string.labs_undo)) }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            TextButton(onClick = { adjusting = true }) { Text(stringResource(R.string.labs_adjust)) }
                            // Tried later: the change waits aside with its build, Po Labs goes on.
                            if (trial.canWait) TextButton(onClick = { act("park") }) { Text(stringResource(R.string.labs_park)) }
                            else TextButton(onClick = { act("later") }) { Text(stringResource(R.string.labs_later)) }
                        }
                    }
                }
            } else if (trial != null && trial.revisions.isNotEmpty()) {
                Card {
                    Text(stringResource(R.string.labs_trial), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                    Text(trial.summary, style = MaterialTheme.typography.bodyMedium)
                    trial.revisions.forEach { Text("→ $it", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                }
            }

            // Contributions written and waiting to be reviewed.
            if (labs.review.isNotEmpty()) {
                Section(stringResource(R.string.labs_review))
                labs.review.forEach { c ->
                    Card {
                        Text(c.title, fontWeight = FontWeight.SemiBold)
                        if (c.userSummary.isNotBlank()) Text(c.userSummary, style = MaterialTheme.typography.bodyMedium)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FilledTonalButton(onClick = { sharing = c }) { Text(stringResource(R.string.labs_share)) }
                            TextButton(onClick = { act("contribution_later", c.id) }) { Text(stringResource(R.string.labs_later)) }
                            TextButton(onClick = { act("contribution_delete", c.id) }) { Text(stringResource(R.string.labs_delete)) }
                        }
                    }
                }
            }

            // The notebook: the requests still to do, and a field to add one.
            Section(stringResource(R.string.labs_notebook, labs.requests.size))
            if (labs.requests.isEmpty()) {
                Text(stringResource(R.string.labs_notebook_empty), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            labs.requests.forEachIndexed { i, r ->
                RequestRow(
                    r, i + 1, current = labs.current == r.id,
                    onUp = if (i > 0) { { act("move", r.id, (i - 1).toString()) } } else null,
                    onFirst = { act("first", r.id) },
                    onHold = { act(if (r.status == "held") "unhold" else "hold", r.id) },
                    onRead = r.sessions.lastOrNull()?.takeIf { pc != null }?.let { last -> { onClose(); state.openConversation(pc!!, "saved:$last") } },
                    onDrop = { act("drop", r.id) },
                )
            }
            // The changes whose test was put off: tried apart, put back on trial, or thrown away.
            if (labs.parked.isNotEmpty()) {
                Section(stringResource(R.string.labs_parked, labs.parked.size))
                labs.parked.forEach { t ->
                    Card {
                        Text(t.summary, style = MaterialTheme.typography.bodyMedium)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FilledTonalButton(onClick = {
                                // Tried on its own build, in a session of its own: the service does it, no session needed.
                                if (overview != null) { onClose(); state.labsTestParked(t.head) } else act("parked_test", text = t.head)
                            }) { Text(stringResource(R.string.labs_test)) }
                            TextButton(onClick = { act("parked_resume", text = t.head) }) { Text(stringResource(R.string.labs_resume_trial)) }
                            TextButton(onClick = { act("parked_drop", text = t.head) }) { Text(stringResource(R.string.labs_delete)) }
                        }
                    }
                }
            }
            // What was already worked on: each request with its sessions, to read again.
            val worked = labs.history.filter { it.sessions.isNotEmpty() }.take(8)
            if (worked.isNotEmpty()) {
                Section(stringResource(R.string.labs_history))
                worked.forEach { r ->
                    Row(Modifier.fillMaxWidth().clickable(enabled = pc != null) { onClose(); state.openConversation(pc!!, "saved:${r.sessions.last()}") }.padding(vertical = 4.dp)) {
                        Text("#${r.id} · ${statusLabel(r.status)}", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.width(140.dp))
                        Text(r.summary, style = MaterialTheme.typography.bodySmall, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    }
                }
            }
            if (labs.done > 0u) {
                Text(stringResource(R.string.labs_done, labs.done.toInt()), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Composer(stringResource(R.string.labs_add_hint)) { act("add", text = it) }
        }
    }
    sharing?.let { c ->
        // Nothing leaves without the user's say-so: what goes where, first.
        AlertDialog(
            onDismissRequest = { sharing = null },
            title = { Text(stringResource(R.string.labs_share_title)) },
            text = { Text(stringResource(R.string.labs_share_text, c.title)) },
            confirmButton = { Button(onClick = { act("share", c.id); sharing = null }) { Text(stringResource(R.string.labs_share)) } },
            dismissButton = { TextButton(onClick = { sharing = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

/** The buttons that fit where Po Labs stands: never more than two or three. */
@Composable
private fun Controls(labs: LabsRec, act: (String, UInt?, String?) -> Unit) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        when (labs.state) {
            "working" -> {
                Button(onClick = { act("take_hand", null, null) }) { Text(stringResource(R.string.labs_take_hand)) }
                OutlinedButton(onClick = { act("pause", null, null) }) { Text(stringResource(R.string.pause)) }
            }
            "front" -> {
                OutlinedButton(onClick = { act("pause", null, null) }) { Text(stringResource(R.string.pause)) }
                TextButton(onClick = { act("stop", null, null) }) { Text(stringResource(R.string.labs_stop)) }
            }
            "paused" -> Button(onClick = { act("resume", null, null) }) { Text(stringResource(R.string.resume)) }
            "idle" -> if (labs.requests.isNotEmpty() || labs.ask in setOf("requests", "adjust", "draft")) {
                Button(onClick = { act("launch", null, null) }) { Text(stringResource(R.string.labs_launch)) }
                if (labs.ask != null && labs.ask != "verdict") TextButton(onClick = { act("later", null, null) }) { Text(stringResource(R.string.labs_later)) }
            }
            else -> {}
        }
    }
}

@Composable
private fun stateLine(labs: LabsRec): String = when (labs.state) {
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

@Composable
private fun statusLabel(status: String): String = when (status) {
    "held" -> stringResource(R.string.labs_status_held)
    "trial" -> stringResource(R.string.labs_status_trial)
    "later" -> stringResource(R.string.labs_status_later)
    "done" -> stringResource(R.string.labs_status_done)
    "refused" -> stringResource(R.string.labs_status_refused)
    "dropped" -> stringResource(R.string.labs_status_dropped)
    else -> stringResource(R.string.labs_status_pending)
}

/** A request in line: its place and what it is; touched, what can be done with it. */
@Composable
private fun RequestRow(r: LabsRequestRec, place: Int, current: Boolean, onUp: (() -> Unit)?, onFirst: () -> Unit, onHold: () -> Unit, onRead: (() -> Unit)?, onDrop: () -> Unit) {
    var more by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable { more = !more }.padding(vertical = 4.dp)) {
        Row(verticalAlignment = Alignment.Top) {
            Text("$place", style = MaterialTheme.typography.titleSmall, color = if (current) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.width(24.dp))
            Column(Modifier.weight(1f)) {
                val kind = when (r.kind) {
                    "bug" -> stringResource(R.string.labs_kind_bug)
                    "improvement" -> stringResource(R.string.labs_kind_improvement)
                    else -> stringResource(R.string.labs_kind_idea)
                }
                val tag = when {
                    current -> " · " + stringResource(R.string.labs_now)
                    r.status == "held" -> " · " + statusLabel(r.status)
                    else -> ""
                }
                Text("#${r.id} · $kind$tag", style = MaterialTheme.typography.labelMedium, color = if (current) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
                Text(r.summary, style = MaterialTheme.typography.bodyMedium, color = if (r.status == "held") MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface)
            }
            if (onUp != null) IconButton(onClick = onUp) { Text("↑", style = MaterialTheme.typography.titleMedium) }
        }
        if (more) {
            Row(Modifier.padding(start = 24.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (!current) TextButton(onClick = onFirst) { Text(stringResource(R.string.labs_first)) }
                TextButton(onClick = onHold) { Text(stringResource(if (r.status == "held") R.string.labs_unhold else R.string.labs_hold)) }
                if (onRead != null) TextButton(onClick = onRead) { Text(stringResource(R.string.labs_read)) }
                TextButton(onClick = onDrop) { Text(stringResource(R.string.labs_drop)) }
            }
        }
    }
}

@Composable
private fun Card(content: @Composable () -> Unit) {
    Surface(shape = RoundedCornerShape(14.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { content() }
    }
}

@Composable
private fun Section(title: String) {
    Text(title, Modifier.padding(top = 6.dp), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
}

/** One line to write and send: a request to add, or what to adjust. */
@Composable
private fun Composer(hint: String, onSend: (String) -> Unit) {
    var text by remember { mutableStateOf("") }
    Row(verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(text, { text = it }, Modifier.weight(1f), placeholder = { Text(hint) }, maxLines = 4)
        IconButton(onClick = { if (text.isNotBlank()) { onSend(text.trim()); text = "" } }, enabled = text.isNotBlank()) {
            Icon(PoIcons.Send, stringResource(R.string.send))
        }
    }
}

/** Po Labs on the home screen: what it does, what waits for the user, how many ideas are in line. */
@Composable
internal fun LabsHomeCard(overview: uniffi.po_mobile.LabsOverviewRec, onClick: () -> Unit) {
    val labs = overview.state
    Surface(shape = RoundedCornerShape(18.dp), color = MaterialTheme.colorScheme.tertiaryContainer, modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(18.dp)).clickable(onClick = onClick)) {
        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            when {
                labs.active() -> CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                else -> Icon(PoIcons.Flask, null, Modifier.size(22.dp))
            }
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text("Po Labs", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                Text(stateLine(labs), style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                val waiting = labs.requests.size
                val parked = labs.parked.size
                if (waiting + parked > 0) {
                    Text(stringResource(R.string.labs_home_counts, waiting, parked), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (labs.trial?.awaitingVerdict == true || labs.ask != null) Box(Modifier.size(9.dp).clip(CircleShape).background(PoColors.Amber))
        }
    }
}
