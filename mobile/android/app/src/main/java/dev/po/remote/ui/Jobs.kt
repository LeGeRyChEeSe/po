package dev.po.remote.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.HoldRec
import uniffi.po_mobile.InputRec
import uniffi.po_mobile.JobRec
import uniffi.po_mobile.ReplayRec

/**
 * The jobs Po started in the background, in the top bar: how many run, a turning ring while one
 * does. They run detached on the PC - they outlive the session and a crash of Po.
 */
@Composable
internal fun JobsChip(jobs: List<JobRec>, onClick: () -> Unit) {
    val running = jobs.count { it.state == "running" }
    Surface(
        Modifier.padding(horizontal = 2.dp).clip(CircleShape).clickable(onClick = onClick),
        shape = CircleShape,
        color = MaterialTheme.colorScheme.secondaryContainer,
    ) {
        Row(Modifier.padding(horizontal = 10.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            if (running > 0) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 1.5.dp)
            else Icon(PoIcons.Terminal, null, Modifier.size(16.dp))
            Spacer(Modifier.width(6.dp))
            Text("${if (running > 0) running else jobs.size}", style = MaterialTheme.typography.labelLarge)
        }
    }
}

/** Every job, as the terminal's list (↓) shows it: where it stands, its last lines, a stop. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun JobsSheet(state: AppState, jobs: List<JobRec>, onClose: () -> Unit) {
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var stopping by remember { mutableStateOf<JobRec?>(null) }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = sheet) {
        Column(
            Modifier.navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(PoIcons.Terminal, null, Modifier.size(22.dp), tint = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.width(10.dp))
                Text(stringResource(R.string.jobs_title), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            }
            Text(stringResource(R.string.jobs_note), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (jobs.isEmpty()) {
                Text(stringResource(R.string.jobs_none), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            jobs.forEach { job -> JobCard(job) { stopping = job } }
        }
    }
    stopping?.let { job ->
        // Stopping reaches every process it started: said before, asked once.
        AlertDialog(
            onDismissRequest = { stopping = null },
            title = { Text(stringResource(R.string.jobs_stop_title)) },
            text = { Text(stringResource(R.string.jobs_stop_text, job.label)) },
            confirmButton = {
                Button(
                    onClick = { state.send(InputRec.Job("stop", job.id)); stopping = null },
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                ) { Text(stringResource(R.string.jobs_stop)) }
            },
            dismissButton = { TextButton(onClick = { stopping = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun JobCard(job: JobRec, onStop: () -> Unit) {
    Surface(shape = CardShape, color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(job.label, Modifier.weight(1f), fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.width(8.dp))
                Text(stateLabel(job), style = MaterialTheme.typography.labelMedium, color = stateColor(job))
            }
            Text("${job.id} · ${job.age}", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text("$ ${job.command}", style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (job.tail.isNotBlank()) {
                Surface(shape = RoundedCornerShape(8.dp), color = MaterialTheme.colorScheme.surface, modifier = Modifier.fillMaxWidth()) {
                    Text(
                        job.tail,
                        Modifier.padding(8.dp).horizontalScroll(rememberScrollState()),
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        softWrap = false,
                    )
                }
            }
            if (job.state == "running") {
                TextButton(onClick = onStop) { Text(stringResource(R.string.jobs_stop), color = MaterialTheme.colorScheme.error) }
            }
        }
    }
}

@Composable
private fun stateLabel(job: JobRec): String = when (job.state) {
    "running" -> stringResource(R.string.jobs_running)
    "done" -> stringResource(R.string.jobs_done)
    "failed" -> stringResource(R.string.jobs_failed, job.code ?: -1)
    "stopped" -> stringResource(R.string.jobs_stopped)
    else -> stringResource(R.string.jobs_ended)
}

@Composable
private fun stateColor(job: JobRec) = when (job.state) {
    "running" -> MaterialTheme.colorScheme.primary
    "failed" -> MaterialTheme.colorScheme.error
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

/**
 * The local engine stopped on purpose by a script (a video generation has the card): why, that
 * it comes back by itself, and the hand back - asked of the script, forced if it does not answer.
 */
@Composable
internal fun HoldBanner(state: AppState, hold: HoldRec) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = LocalPo.current.attention.copy(alpha = 0.14f),
        border = BorderStroke(1.dp, LocalPo.current.attention.copy(alpha = 0.35f)),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
    ) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(PoIcons.Pause, null, Modifier.size(16.dp), tint = LocalPo.current.attention)
                Spacer(Modifier.width(8.dp))
                Text(
                    when {
                        hold.mayForce -> stringResource(R.string.hold_silent)
                        hold.takeBack -> stringResource(R.string.hold_asked)
                        else -> stringResource(R.string.hold_line, hold.reason, (hold.sinceSecs / 60u).toInt())
                    },
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.weight(1f),
                )
            }
            when {
                hold.mayForce -> Button(
                    onClick = { state.send(InputRec.TakeBack) },
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                ) { Text(stringResource(R.string.hold_force)) }
                !hold.takeBack -> FilledTonalButton(onClick = { state.send(InputRec.TakeBack) }) { Text(stringResource(R.string.hold_take_back)) }
                else -> {}
            }
        }
    }
}

/**
 * A task a pack's model is doing that other models may replay: a discreet line while it stands,
 * which opens the choice of models when touched (and keeps the session waiting for it).
 */
@Composable
internal fun ReplayChip(state: AppState, replay: ReplayRec) {
    val open = replay.stage == "open"
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.primary.copy(alpha = 0.08f),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 2.dp)
            .clip(RoundedCornerShape(10.dp))
            .clickable(enabled = open) { state.command("/replay") },
    ) {
        Text(
            replay.hint,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.primary,
            maxLines = 2,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
        )
    }
}
