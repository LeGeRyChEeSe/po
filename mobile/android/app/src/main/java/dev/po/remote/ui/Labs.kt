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
internal fun LabsSheet(state: AppState, labs: LabsRec, onClose: () -> Unit) {
    fun act(action: String, id: UInt? = null, text: String? = null) = state.send(InputRec.Labs(action, id, text))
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

            // What Po proposes now: the change on trial first.
            val trial = labs.trial
            if (trial != null && trial.awaitingVerdict) {
                Card {
                    Text(stringResource(R.string.labs_trial), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                    Text(trial.summary, style = MaterialTheme.typography.bodyMedium)
                    if (adjusting) {
                        Composer(stringResource(R.string.labs_adjust_hint)) { act("adjust", text = it); adjusting = false }
                    } else {
                        // Tried apart, in a session of its own on the change's build: the user's Po
                        // is not touched until kept.
                        state.open?.first?.let { pc ->
                            Button(onClick = { onClose(); state.labsTest(pc) }) { Text(stringResource(R.string.labs_test)) }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = { act("keep") }) { Text(stringResource(R.string.labs_keep)) }
                            OutlinedButton(onClick = { act("undo") }) { Text(stringResource(R.string.labs_undo)) }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            TextButton(onClick = { adjusting = true }) { Text(stringResource(R.string.labs_adjust)) }
                            TextButton(onClick = { act("later") }) { Text(stringResource(R.string.labs_later)) }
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
            labs.requests.forEach { r -> RequestRow(r) { act("drop", r.id) } }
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
private fun RequestRow(r: LabsRequestRec, onDrop: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top) {
        Column(Modifier.weight(1f)) {
            val kind = when (r.kind) {
                "bug" -> stringResource(R.string.labs_kind_bug)
                "improvement" -> stringResource(R.string.labs_kind_improvement)
                else -> stringResource(R.string.labs_kind_idea)
            }
            Text("#${r.id} · $kind", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(r.summary, style = MaterialTheme.typography.bodyMedium)
        }
        IconButton(onClick = onDrop) { Icon(Icons.Default.Close, stringResource(R.string.labs_drop), Modifier.size(18.dp)) }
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
