package dev.po.remote.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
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
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import kotlinx.coroutines.delay
import uniffi.po_mobile.StudioLiveRec
import uniffi.po_mobile.StudioStageRec

/*
 * A Studio generation followed as it goes, wherever it was started (the Studio, or a session's
 * `generate`): a ComfyUI made simple - the stages of its workflow, the step it is at, the image as
 * it forms, the time left - rather than a spinner for tens of minutes.
 */

/** Reads where the generation stands, every second and a half while [active]. */
@Composable
internal fun FollowStudioLive(state: AppState, pc: String?, active: Boolean) {
    LaunchedEffect(pc, active) {
        while (active && pc != null) {
            state.pollStudioLive(pc)
            delay(1500)
        }
    }
}

/** A time said short: 42 s, 4 min 05, 1 h 12. */
internal fun shortTime(secs: Long): String = when {
    secs < 60 -> "$secs s"
    secs < 3600 -> if (secs < 600) "%d min %02d".format(secs / 60, secs % 60) else "${secs / 60} min"
    else -> "%d h %02d".format(secs / 3600, (secs % 3600) / 60)
}

@Composable
private fun kindLabel(kind: String?): String? = when (kind) {
    "load" -> stringResource(R.string.sl_kind_load)
    "text" -> stringResource(R.string.sl_kind_text)
    "image" -> stringResource(R.string.sl_kind_image)
    "latent" -> stringResource(R.string.sl_kind_latent)
    "sample" -> stringResource(R.string.sl_kind_sample)
    "decode" -> stringResource(R.string.sl_kind_decode)
    "save" -> stringResource(R.string.sl_kind_save)
    else -> null
}

@Composable
private fun phaseLabel(phase: Int): String = when (phase) {
    1 -> stringResource(R.string.sl_phase_1)
    2 -> stringResource(R.string.sl_phase_2)
    3 -> stringResource(R.string.sl_phase_3)
    5 -> stringResource(R.string.sl_phase_5)
    6 -> stringResource(R.string.sl_phase_6)
    else -> stringResource(R.string.sl_kind_sample)
}

/** What it does now, in a few words: "Génération · pas 12/20 · passe 1/2". */
@Composable
private fun nowDoing(live: StudioLiveRec): String {
    val phase = live.phase.toInt()
    if (phase != 4) return phaseLabel(phase)
    val what = kindLabel(live.nodeKind) ?: live.node ?: stringResource(if (live.pass == "sound") R.string.sl_sound else R.string.sl_waiting_comfy)
    val parts = mutableListOf(what)
    if (live.steps > 0u) parts += stringResource(R.string.sl_steps, live.step.toInt(), live.steps.toInt())
    if (live.nodeKind == "sample") {
        live.stages.firstOrNull { it.kind == "sample" }?.takeIf { it.nodes > 1u }?.let {
            parts += stringResource(R.string.sl_pass, (it.finished + 1u).coerceAtMost(it.nodes).toInt(), it.nodes.toInt())
        }
    }
    return parts.joinToString(" · ")
}

/** The share of the whole run done, when the time left is known. */
private fun overall(live: StudioLiveRec): Float? {
    if (live.done) return 1f
    val left = live.etaSecs?.toFloat() ?: return null
    val gone = live.elapsedSecs.toFloat()
    return if (gone + left <= 0f) null else (gone / (gone + left)).coerceIn(0f, 1f)
}

@Composable
private fun timesLine(live: StudioLiveRec): String = when {
    live.done && live.error == null -> stringResource(R.string.sl_done_in, shortTime(live.elapsedSecs.toLong()))
    live.done -> stringResource(R.string.sl_elapsed, shortTime(live.elapsedSecs.toLong()))
    live.etaSecs != null -> stringResource(R.string.sl_left, shortTime(live.etaSecs!!.toLong())) + " · " + stringResource(R.string.sl_elapsed, shortTime(live.elapsedSecs.toLong()))
    else -> stringResource(R.string.sl_left_unknown) + " · " + stringResource(R.string.sl_elapsed, shortTime(live.elapsedSecs.toLong()))
}

@Composable
private fun PreviewBox(preview: android.graphics.Bitmap?, size: androidx.compose.ui.unit.Dp) {
    Box(
        Modifier.size(size).clip(RoundedCornerShape(10.dp)).background(MaterialTheme.colorScheme.surfaceVariant),
        contentAlignment = Alignment.Center,
    ) {
        if (preview != null) {
            Image(preview.asImageBitmap(), null, Modifier.size(size), contentScale = ContentScale.Crop)
        } else {
            CircularProgressIndicator(Modifier.size(size / 3), strokeWidth = 2.dp)
        }
    }
}

/**
 * The generation in a card: the image as it forms, what it does now, the share done and the time
 * left. Touched, its details.
 */
@Composable
internal fun StudioLiveCard(state: AppState, live: StudioLiveRec) {
    var open by remember { mutableStateOf(false) }
    val failed = live.done && live.error != null
    CutCard(if (failed) Tone.Broken.color() else Tone.Running.color(), onClick = { open = true }) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            PreviewBox(state.studioPreview, 64.dp)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    stringResource(if (failed) R.string.st_failed else if (live.pass == "sound") R.string.sl_title_sound else R.string.sl_title_video),
                    fontWeight = FontWeight.SemiBold,
                    color = if (failed) Tone.Broken.color() else Color.Unspecified,
                )
                Text(
                    if (failed) live.error.orEmpty() else nowDoing(live),
                    fontSize = 13.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        if (!live.done) {
            val share = overall(live)
            if (share != null) LinearProgressIndicator({ share }, Modifier.fillMaxWidth().padding(top = 4.dp))
            else LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 4.dp))
        }
        Text(timesLine(live), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (open) StudioLiveSheet(state) { open = false }
}

/** The generation in one line above the composer of a session: touched, its details. */
@Composable
internal fun StudioLiveStrip(state: AppState, live: StudioLiveRec) {
    var open by remember { mutableStateOf(false) }
    val accent = Tone.Running.color()
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = accent.copy(alpha = 0.10f),
        border = BorderStroke(1.dp, accent.copy(alpha = 0.35f)),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp).clip(RoundedCornerShape(10.dp)).clickable { open = true },
    ) {
        Column(Modifier.padding(horizontal = 10.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                PreviewBox(state.studioPreview, 36.dp)
                Spacer(Modifier.width(10.dp))
                Column(Modifier.weight(1f)) {
                    Text(nowDoing(live), style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(timesLine(live), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
                }
            }
            val share = overall(live)
            if (share != null) LinearProgressIndicator({ share }, Modifier.fillMaxWidth()) else LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
    if (open) StudioLiveSheet(state) { open = false }
}

private enum class RowState { Waiting, Running, Done, Failed }

/**
 * The details: the image as it forms, then the run as a short line of stages - the preparation
 * (the local engine paused, the card freed, ComfyUI started), the workflow's own stages, the sound,
 * the end - each with where it stands and its time; the one running with its steps and pace.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun StudioLiveSheet(state: AppState, onClose: () -> Unit) {
    val live = state.studioLive
    if (live == null) {
        LaunchedEffect(Unit) { onClose() }
        return
    }
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val failed = live.done && live.error != null
    val phase = live.phase.toInt()
    ModalBottomSheet(onDismissRequest = onClose, sheetState = sheet) {
        Column(
            Modifier.navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                stringResource(if (live.pass == "sound") R.string.sl_title_sound else R.string.sl_title_video),
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold,
            )
            Text(live.workflow, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
            state.studioPreview?.let {
                Image(
                    it.asImageBitmap(),
                    null,
                    Modifier.fillMaxWidth().heightIn(max = 280.dp).clip(RoundedCornerShape(12.dp)),
                    contentScale = ContentScale.Fit,
                )
            }
            if (live.prompt.isNotBlank()) {
                Text(live.prompt, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            if (!live.done) {
                val share = overall(live)
                if (share != null) LinearProgressIndicator({ share }, Modifier.fillMaxWidth()) else LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            Text(timesLine(live), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.size(2.dp))
            // The preparation: one row, its phase said while it lasts.
            val prepared = phase >= 4 || live.stages.isNotEmpty()
            StageRow(
                stringResource(R.string.sl_prepare),
                when { prepared -> RowState.Done; failed -> RowState.Failed; else -> RowState.Running },
                detail = if (!prepared) phaseLabel(phase) else null,
            )
            // The video, already made, while its sound is added.
            if (live.pass == "sound" && live.withSound) StageRow(stringResource(R.string.sl_video_made), RowState.Done)
            live.stages.forEach { stage -> WorkflowStage(live, stage, failed) }
            if (live.pass == "video" && live.withSound) StageRow(stringResource(R.string.sl_sound), RowState.Waiting)
            StageRow(
                stringResource(R.string.sl_finish),
                when {
                    live.done && !failed -> RowState.Done
                    phase >= 5 && !live.done -> RowState.Running
                    else -> RowState.Waiting
                },
                detail = if (phase >= 5 && !live.done) phaseLabel(phase) else null,
            )
            live.error?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = Tone.Broken.color()) }
            live.result?.let {
                Text(stringResource(R.string.sl_result, it.substringAfterLast('\\').substringAfterLast('/')), style = MaterialTheme.typography.bodySmall, color = Tone.Done.color())
            }
        }
    }
}

@Composable
private fun WorkflowStage(live: StudioLiveRec, stage: StudioStageRec, failed: Boolean) {
    val running = stage.state == "running" && !live.done
    val rowState = when {
        stage.state == "done" -> RowState.Done
        running -> RowState.Running
        failed && stage.state == "running" -> RowState.Failed
        else -> RowState.Waiting
    }
    val label = kindLabel(stage.kind) ?: stage.kind
    val details = mutableListOf<String>()
    if (stage.cached) details += stringResource(R.string.sl_cached)
    if (stage.kind == "sample" && stage.nodes > 1u) {
        details += stringResource(R.string.sl_passes, stage.nodes.toInt())
    } else if (stage.nodes > 1u && stage.state != "done") {
        details += "${stage.finished}/${stage.nodes}"
    }
    val ownsSteps = running && live.nodeKind == stage.kind && live.steps > 0u
    if (ownsSteps) {
        details += stringResource(R.string.sl_steps, live.step.toInt(), live.steps.toInt())
        if (stage.kind == "sample" && stage.nodes > 1u) details += stringResource(R.string.sl_pass, (stage.finished + 1u).coerceAtMost(stage.nodes).toInt(), stage.nodes.toInt())
        if (stage.kind == "sample") live.secsPerStep?.let { details += stringResource(R.string.sl_pace, "%.1f".format(it)) }
    }
    // A stage running alone without steps: which node of it (the user's own names show here).
    if (running && !ownsSteps && live.node != null && live.nodeKind == stage.kind && stage.nodes > 1u) details += live.node!!
    StageRow(
        label,
        rowState,
        detail = details.joinToString(" · ").ifBlank { null },
        secs = stage.secs.takeIf { it >= 1f && !stage.cached }?.toLong(),
        progress = if (ownsSteps) live.step.toFloat() / live.steps.toFloat() else null,
    )
}

@Composable
private fun StageRow(label: String, state: RowState, detail: String? = null, secs: Long? = null, progress: Float? = null) {
    val color = when (state) {
        RowState.Done -> Tone.Done.color()
        RowState.Running -> Tone.Running.color()
        RowState.Failed -> Tone.Broken.color()
        RowState.Waiting -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.45f)
    }
    Row(verticalAlignment = Alignment.Top) {
        Box(Modifier.padding(top = 3.dp).size(14.dp), contentAlignment = Alignment.Center) {
            if (state == RowState.Running) CircularProgressIndicator(Modifier.size(13.dp), strokeWidth = 1.5.dp, color = color)
            else Box(Modifier.size(10.dp).clip(CircleShape).background(color))
        }
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    label,
                    Modifier.weight(1f),
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = if (state == RowState.Running) FontWeight.SemiBold else FontWeight.Normal,
                    color = if (state == RowState.Waiting) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                )
                secs?.let { Text(shortTime(it), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
            detail?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis) }
            progress?.let { LinearProgressIndicator({ it.coerceIn(0f, 1f) }, Modifier.fillMaxWidth().padding(top = 2.dp)) }
        }
    }
}
