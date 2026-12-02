package dev.po.remote.ui

import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.foundation.verticalScroll
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import dev.po.remote.AppState
import dev.po.remote.R
import kotlinx.coroutines.delay
import uniffi.po_mobile.StudioItemRec
import uniffi.po_mobile.StudioRec

private enum class StudioTab { Generate, Gallery, Models, Workflows }

/**
 * The Studio: what Po generates on the PC (videos now; images and sound to come) - a new
 * generation (prompt, image, workflow) followed as it goes, the gallery of what was made, the
 * models ComfyUI reads, the workflows and what each lacks, and ComfyUI's state.
 */
@Composable
fun StudioScreen(state: AppState) {
    val pc = state.pcs.firstOrNull { it.reachable }?.id
    var tab by remember { mutableStateOf(StudioTab.Generate) }
    var playing by remember { mutableStateOf<StudioItemRec?>(null) }
    val studio = state.studio
    LaunchedEffect(pc) { pc?.let { state.loadStudio(it) } }
    // While a generation runs, its step is followed; the gallery comes back when it is over.
    val running = studio?.job?.let { !it.done } == true
    LaunchedEffect(running, pc) {
        while (running && pc != null) {
            delay(3000)
            state.loadStudio(pc)
        }
    }
    BackHandler { state.back() }
    Ground {
        Column(Modifier.fillMaxSize().statusBarsPadding()) {
            Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 8.dp, top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = { state.back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back)) }
                Text(stringResource(R.string.st_title), fontSize = 22.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                IconButton(onClick = { pc?.let { state.loadStudio(it) } }) { Icon(Icons.Default.Refresh, stringResource(R.string.refresh)) }
            }
            if (pc == null) {
                Text(stringResource(R.string.st_no_pc), Modifier.padding(20.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                return@Column
            }
            if (studio == null) {
                Box(Modifier.fillMaxWidth().height(200.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp) }
                return@Column
            }
            ComfyLine(state, pc, studio)
            if (!studio.setUp) {
                Text(stringResource(R.string.st_not_set_up), Modifier.padding(20.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                return@Column
            }
            Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StudioTab.entries.forEach { t ->
                    val label = when (t) {
                        StudioTab.Generate -> stringResource(R.string.st_generate)
                        StudioTab.Gallery -> stringResource(R.string.st_gallery, studio.gallery.size)
                        StudioTab.Models -> stringResource(R.string.st_models)
                        StudioTab.Workflows -> stringResource(R.string.st_workflows)
                    }
                    StudioPill(label, tab == t) { tab = t }
                }
            }
            when (tab) {
                StudioTab.Generate -> GenerateTab(state, pc, studio) { tab = StudioTab.Gallery }
                StudioTab.Gallery -> GalleryTab(state, pc, studio) { playing = it }
                StudioTab.Models -> ModelsTab(studio)
                StudioTab.Workflows -> WorkflowsTab(state, pc, studio)
            }
        }
    }
    playing?.let { item -> PlayerDialog(state, pc ?: return, item) { playing = null } }
}

/** ComfyUI: set up, ready, running; its version, Po's own installs, installing or switching. */
@Composable
private fun ComfyLine(state: AppState, pc: String, studio: StudioRec) {
    var task by remember { mutableStateOf<uniffi.po_mobile.EngineTaskRec?>(null) }
    var following by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf(false) }
    LaunchedEffect(pc) { state.engineTask(pc, "comfyui") { t -> task = t; following = t != null && t.stage != "done" && t.stage != "failed" } }
    LaunchedEffect(following) {
        while (following) {
            delay(1500)
            state.engineTask(pc, "comfyui") { t ->
                task = t
                if (t == null || t.stage == "done" || t.stage == "failed") {
                    following = false
                    state.loadStudio(pc)
                }
            }
        }
    }
    val (text, color) = when {
        !studio.setUp -> stringResource(R.string.st_comfy_none) to MaterialTheme.colorScheme.error
        studio.comfyRunning -> stringResource(R.string.st_comfy_running) to LocalPo.current.ok
        studio.comfyReady -> stringResource(R.string.st_comfy_ready) to MaterialTheme.colorScheme.onSurfaceVariant
        else -> stringResource(R.string.st_comfy_broken) to MaterialTheme.colorScheme.error
    }
    CutCard(color.copy(alpha = 0.6f), Modifier.padding(horizontal = 16.dp)) {
        Text("ComfyUI \u00B7 $text", fontWeight = FontWeight.SemiBold, color = color, fontSize = 14.sp)
        if (studio.comfyDir.isNotBlank()) Text(studio.comfyDir, fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2)
        studio.gpu?.let { Text(stringResource(R.string.st_gpu, it), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        studio.comfyVersion?.let { v ->
            Text(stringResource(if (studio.comfyManaged) R.string.st_comfy_po else R.string.st_comfy_yours, v), fontSize = 12.sp, color = if (studio.comfyManaged) LocalPo.current.ok else MaterialTheme.colorScheme.onSurfaceVariant)
        }
        val running = task
        if (running != null && (following || running.stage == "failed")) {
            val fraction = if (running.totalBytes > 0u) (running.doneBytes.toFloat() / running.totalBytes.toFloat()).coerceIn(0f, 1f) else 0f
            Text("${running.folder} \u00B7 ${running.stage} \u00B7 ${running.doneBytes / 1_048_576u} / ${running.totalBytes / 1_048_576u} Mo", fontSize = 12.sp, modifier = Modifier.padding(top = 4.dp))
            if (running.stage != "failed") LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
            running.error?.let { Text(it, fontSize = 12.sp, color = MaterialTheme.colorScheme.error) }
        }
        if (!following) Row(Modifier.padding(top = 6.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            StudioPill(stringResource(if (studio.comfyInstalls.isEmpty()) R.string.st_comfy_install else R.string.st_comfy_update), false) {
                state.studioInstallComfy(pc) { following = true }
            }
            val ours = studio.comfyInstalls.firstOrNull { it.active }
            if (ours != null && !studio.comfyManaged) StudioPill(stringResource(R.string.st_comfy_use_po), false) { state.studioUseComfy(pc, ours.folder) }
            if (studio.comfyManaged && studio.comfyOutside != null) StudioPill(stringResource(R.string.st_comfy_use_yours), false) { state.studioUseComfy(pc, null) }
            if (studio.comfyVersion != null) StudioPill(stringResource(R.string.sp_ask), false) { asking = true }
        }
        if (asking) SupportSheet(state, pc, "comfyui", "ComfyUI") { asking = false }
    }
}

@Composable
private fun GenerateTab(state: AppState, pc: String, studio: StudioRec, onGallery: () -> Unit) {
    val context = LocalContext.current
    var prompt by remember { mutableStateOf("") }
    var negative by remember { mutableStateOf("") }
    var workflow by remember { mutableStateOf(studio.workflows.firstOrNull { it.default }?.name ?: studio.workflows.firstOrNull()?.name) }
    var image by remember { mutableStateOf<ByteArray?>(null) }
    var imageName by remember { mutableStateOf("image.png") }
    // Length and size: the workflow's own unless chosen.
    var seconds by remember { mutableStateOf<UInt?>(null) }
    var size by remember { mutableStateOf<Pair<UInt, UInt>?>(null) }
    // A sound added after the video (MMAudio): off, or on with what is heard (empty: the prompt).
    var withSound by remember { mutableStateOf(false) }
    var heard by remember { mutableStateOf("") }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        image = runCatching { context.contentResolver.openInputStream(uri)?.use { it.readBytes() } }.getOrNull()
        imageName = "image." + (context.contentResolver.getType(uri)?.substringAfter('/') ?: "png")
    }
    val chosen = studio.workflows.firstOrNull { it.name == workflow }
    val job = studio.job
    LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (job != null && (!job.done || job.error != null)) item {
            CutCard(MaterialTheme.colorScheme.primary) {
                Text(if (job.done) stringResource(R.string.st_failed) else stringResource(R.string.st_running), fontWeight = FontWeight.SemiBold)
                Text(job.step, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3)
                if (!job.done) LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 6.dp))
                job.error?.let { Text(it, fontSize = 12.sp, color = MaterialTheme.colorScheme.error) }
            }
        }
        if (job != null && job.done && job.video != null) item {
            CutCard(LocalPo.current.ok, onClick = onGallery) {
                Text(stringResource(R.string.st_done), fontWeight = FontWeight.SemiBold, color = LocalPo.current.ok)
                Text(job.video!!.substringAfterLast('\\').substringAfterLast('/'), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        item {
            Text(stringResource(R.string.st_workflow), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Row(Modifier.padding(top = 6.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                studio.workflows.forEach { w -> StudioPill(w.name.replace('_', ' '), workflow == w.name) { workflow = w.name } }
            }
            chosen?.takeIf { it.missing.isNotEmpty() }?.let { Text(stringResource(R.string.st_missing, it.missing.size), fontSize = 12.sp, color = LocalPo.current.warn, modifier = Modifier.padding(top = 4.dp)) }
        }
        if (chosen?.kind == "video") item {
            val fps = chosen.fps ?: 16f
            val own = chosen.frames?.let { ((it.toInt() - 1) / fps).toInt().coerceAtLeast(1) }
            Text(stringResource(R.string.st_length), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Row(Modifier.padding(top = 6.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StudioPill(stringResource(R.string.st_own, own?.let { "$it s" } ?: "-"), seconds == null) { seconds = null }
                listOf(3u, 5u, 8u).filter { it.toInt() != own }.forEach { s -> StudioPill("$s s", seconds == s) { seconds = s } }
            }
            val w = chosen.width
            val h = chosen.height
            if (w != null && h != null) {
                Text(stringResource(R.string.st_size), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 8.dp))
                Row(Modifier.padding(top = 6.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    StudioPill(stringResource(R.string.st_own, "${w}\u00D7${h}"), size == null) { size = null }
                    val small = Pair(w * 2u / 3u / 16u * 16u, h * 2u / 3u / 16u * 16u)
                    val large = Pair(w * 4u / 3u / 16u * 16u, h * 4u / 3u / 16u * 16u)
                    StudioPill("${small.first}\u00D7${small.second}", size == small) { size = small }
                    StudioPill("${large.first}\u00D7${large.second}", size == large) { size = large }
                }
            }
            Text(stringResource(R.string.st_longer_note), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
            Text(stringResource(R.string.st_sound), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 8.dp))
            Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StudioPill(stringResource(R.string.st_sound_off), !withSound) { withSound = false }
                StudioPill(stringResource(R.string.st_sound_on), withSound) { withSound = true }
            }
            if (withSound) {
                OutlinedTextField(
                    heard, { heard = it }, modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
                    label = { Text(stringResource(R.string.st_sound_heard)) }, placeholder = { Text(stringResource(R.string.st_sound_hint)) },
                )
            }
        }
        item {
            OutlinedTextField(prompt, { prompt = it }, modifier = Modifier.fillMaxWidth(), minLines = 3, label = { Text(stringResource(R.string.st_prompt)) })
        }
        item {
            OutlinedTextField(negative, { negative = it }, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.st_negative)) })
        }
        if (chosen?.needsImage == true || chosen?.takesImage == true) item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                val shown = image?.let { remember(it) { android.graphics.BitmapFactory.decodeByteArray(it, 0, it.size) } }
                if (shown != null) {
                    Image(shown.asImageBitmap(), null, Modifier.size(72.dp).clip(RoundedCornerShape(10.dp)), contentScale = ContentScale.Crop)
                    Spacer(Modifier.width(10.dp))
                }
                StudioPill(stringResource(if (image == null) R.string.st_pick_image else R.string.st_change_image), false) {
                    pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                }
            }
            Text(stringResource(if (chosen?.needsImage == true) R.string.st_needs_image else R.string.st_takes_image), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
        }
        item {
            val ready = prompt.isNotBlank() && (chosen?.needsImage != true || image != null) && job?.done != false
            Box(
                Modifier.fillMaxWidth().height(50.dp).clip(RoundedCornerShape(25.dp))
                    .background(if (ready) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHighest)
                    .clickable(enabled = ready) { state.studioGenerate(pc, prompt.trim(), negative.trim().ifBlank { null }, workflow, image, imageName, size, seconds, if (withSound) heard.trim() else null) },
                contentAlignment = Alignment.Center,
            ) { Text(stringResource(R.string.st_go), color = if (ready) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant, fontWeight = FontWeight.SemiBold) }
            Text(stringResource(R.string.st_engine_note), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp, bottom = 24.dp))
        }
    }
}

@Composable
private fun GalleryTab(state: AppState, pc: String, studio: StudioRec, onPlay: (StudioItemRec) -> Unit) {
    if (studio.gallery.isEmpty()) {
        Text(stringResource(R.string.st_gallery_empty), Modifier.padding(20.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    LazyVerticalGrid(GridCells.Fixed(2), Modifier.fillMaxSize().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(studio.gallery, key = { it.path }) { item ->
            Column(Modifier.clip(RoundedCornerShape(12.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).clickable { onPlay(item) }) {
                Thumb(state, pc, item.path, Modifier.fillMaxWidth().aspectRatio(1.4f))
                Text(item.prompt ?: item.name, fontSize = 11.sp, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(8.dp))
            }
        }
    }
}

@Composable
private fun Thumb(state: AppState, pc: String, path: String, modifier: Modifier) {
    var bitmap by remember(path) { mutableStateOf<android.graphics.Bitmap?>(null) }
    LaunchedEffect(path) { state.studioThumb(pc, path) { bitmap = it } }
    val shown = bitmap
    if (shown != null) Image(shown.asImageBitmap(), null, modifier, contentScale = ContentScale.Crop)
    else Box(modifier.background(MaterialTheme.colorScheme.surfaceContainerHighest))
}

@Composable
private fun PlayerDialog(state: AppState, pc: String, item: StudioItemRec, onClose: () -> Unit) {
    var file by remember(item.path) { mutableStateOf<java.io.File?>(null) }
    var failed by remember(item.path) { mutableStateOf(false) }
    var removing by remember { mutableStateOf(false) }
    var sounding by remember { mutableStateOf(false) }
    var heard by remember { mutableStateOf("") }
    LaunchedEffect(item.path) { state.studioFile(pc, item.path) { f -> file = f; failed = f == null } }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(item.name, fontSize = 14.sp) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val shown = file
                when {
                    shown != null -> AndroidView(
                        factory = { context ->
                            android.widget.VideoView(context).apply {
                                setVideoPath(shown.absolutePath)
                                // With its sound, when it has one.
                                setOnPreparedListener { it.isLooping = true; it.setVolume(1f, 1f); start() }
                                setOnClickListener { if (isPlaying) pause() else start() }
                            }
                        },
                        modifier = Modifier.fillMaxWidth().aspectRatio(1.5f).clip(RoundedCornerShape(10.dp)),
                    )
                    failed -> Text(stringResource(R.string.st_cannot_play), color = MaterialTheme.colorScheme.error)
                    else -> Box(Modifier.fillMaxWidth().height(160.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp) }
                }
                item.prompt?.let { Text(it, fontSize = 13.sp) }
                val facts = listOfNotNull(item.workflow, item.seconds?.let { "%.0f s".format(it) }, "%.1f Mo".format(item.bytes.toDouble() / 1_048_576.0))
                Text(facts.joinToString(" \u00B7 "), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (item.kind == "video") {
                    if (!sounding) {
                        StudioPill(stringResource(R.string.st_add_sound), false) { sounding = true }
                    } else {
                        OutlinedTextField(
                            heard, { heard = it }, modifier = Modifier.fillMaxWidth(),
                            label = { Text(stringResource(R.string.st_sound_heard)) }, placeholder = { Text(stringResource(R.string.st_sound_hint)) },
                        )
                        StudioPill(stringResource(R.string.st_add_sound_go), true) { state.studioAddSound(pc, item.path, heard.trim()); onClose() }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.close)) } },
        dismissButton = { TextButton(onClick = { removing = true }) { Text(stringResource(R.string.st_remove), color = MaterialTheme.colorScheme.error) } },
    )
    if (removing) {
        AlertDialog(
            onDismissRequest = { removing = false },
            title = { Text(stringResource(R.string.st_remove_title)) },
            text = { Text(item.name) },
            confirmButton = { TextButton(onClick = { removing = false; state.studioRemove(pc, item.path); onClose() }) { Text(stringResource(R.string.st_remove), color = MaterialTheme.colorScheme.error) } },
            dismissButton = { TextButton(onClick = { removing = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun ModelsTab(studio: StudioRec) {
    var open by remember { mutableStateOf<String?>(null) }
    LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(studio.models, key = { it.kind }) { g ->
            CutCard(MaterialTheme.colorScheme.outlineVariant, onClick = { open = if (open == g.kind) null else g.kind }) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(g.kind.replace('_', ' '), fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                    Text("${g.files.size} \u00B7 ${"%.1f".format(g.bytes.toDouble() / 1e9)} Go", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (open == g.kind) g.files.forEach { f -> Text(f, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
        }
        item { Spacer(Modifier.height(24.dp)) }
    }
}

@Composable
private fun WorkflowsTab(state: AppState, pc: String, studio: StudioRec) {
    val context = LocalContext.current
    // A ComfyUI JSON file from the phone (saved from its interface, or exported as API).
    val open = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        val text = runCatching { context.contentResolver.openInputStream(uri)?.use { it.readBytes().decodeToString() } }.getOrNull() ?: return@rememberLauncherForActivityResult
        // The file's own name (the address may only carry a number).
        val shown = runCatching {
            context.contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c -> if (c.moveToFirst()) c.getString(0) else null }
        }.getOrNull()
        val name = (shown ?: uri.lastPathSegment?.substringAfterLast('/')?.substringAfterLast(':') ?: "workflow").removeSuffix(".json")
        state.studioImportWorkflow(pc, name, text)
    }
    var fetching by remember { mutableStateOf<String?>(null) }
    fetching?.let { name -> MissingModelsSheet(state, pc, name) { fetching = null; state.loadStudio(pc) } }
    LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item { StudioPill(stringResource(R.string.st_import), false) { open.launch(arrayOf("application/json", "text/plain", "*/*")) } }
        items(studio.workflows, key = { it.name }) { w ->
            CutCard(if (w.missing.isEmpty()) LocalPo.current.ok.copy(alpha = 0.6f) else LocalPo.current.warn) {
                Text((if (w.default) "\u2605 " else "") + w.name.replace('_', ' '), fontWeight = FontWeight.SemiBold)
                val kind = when (w.kind) { "video" -> stringResource(R.string.st_kind_video); "audio" -> stringResource(R.string.st_kind_audio); else -> stringResource(R.string.st_kind_image) }
                Text(kind + if (w.needsImage) " \u00B7 " + stringResource(R.string.st_from_image) else "", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                w.models.forEach { m ->
                    val lacking = m in w.missing
                    Text((if (lacking) "\u2717 " else "\u2713 ") + m, fontSize = 11.sp, color = if (lacking) LocalPo.current.warn else MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (w.missing.isNotEmpty()) {
                    Box(Modifier.padding(top = 8.dp)) { StudioPill(stringResource(R.string.st_find_models), false) { fetching = w.name } }
                }
            }
        }
        item { Text(stringResource(R.string.st_workflows_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp)) }
    }
}

/**
 * The models a workflow lacks: where Po found each (Hugging Face, exact name, checked) and its
 * size, one button to download them all, followed as it goes; for one Po did not find, an
 * address the user gives (Civitai...).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MissingModelsSheet(state: AppState, pc: String, workflow: String, onClose: () -> Unit) {
    var sources by remember { mutableStateOf<List<uniffi.po_mobile.StudioSourceRec>?>(null) }
    var task by remember { mutableStateOf<uniffi.po_mobile.EngineTaskRec?>(null) }
    var started by remember { mutableStateOf(false) }
    val addresses = remember { mutableStateMapOf<String, String>() }
    LaunchedEffect(workflow) { state.studioSources(pc, workflow) { sources = it ?: emptyList() } }
    LaunchedEffect(started) {
        while (started) {
            state.engineTask(pc, "studio-models") { task = it }
            kotlinx.coroutines.delay(800)
            if (task?.stage == "done" || task?.stage == "failed") {
                started = false
                state.studioSources(pc, workflow) { sources = it ?: emptyList() }
            }
        }
    }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 20.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.st_models_of, workflow.replace('_', ' ')), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            val list = sources
            when {
                list == null -> {
                    Text(stringResource(R.string.st_models_searching), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                }
                list.isEmpty() -> Text(stringResource(R.string.st_models_all), color = LocalPo.current.ok, fontWeight = FontWeight.SemiBold)
                else -> {
                    list.forEach { s ->
                        CutCard(if (s.repo != null) MaterialTheme.colorScheme.outlineVariant else LocalPo.current.warn) {
                            Text(s.file, fontWeight = FontWeight.SemiBold, fontSize = 13.sp)
                            if (s.repo != null) {
                                Text(stringResource(R.string.st_models_found, s.repo!!, gb(s.bytes)), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            } else {
                                Text(stringResource(R.string.st_models_not_found), fontSize = 12.sp, color = LocalPo.current.warn)
                                OutlinedTextField(
                                    addresses[s.file].orEmpty(), { addresses[s.file] = it }, singleLine = true, modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
                                    label = { Text(stringResource(R.string.st_models_address)) },
                                )
                                val url = addresses[s.file].orEmpty().trim()
                                if (url.startsWith("http") && !started) {
                                    Box(Modifier.padding(top = 6.dp)) {
                                        StudioPill(stringResource(R.string.st_models_take), false) { state.studioFetchModels(pc, workflow, s.file, url) { started = true } }
                                    }
                                }
                            }
                            Text(stringResource(R.string.st_models_into, s.folder), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    val found = list.filter { it.repo != null }
                    val t = task
                    if (t != null && (started || t.stage == "failed")) {
                        val fraction = if (t.totalBytes > 0u) (t.doneBytes.toDouble() / t.totalBytes.toDouble()).toFloat() else 0f
                        Text(stringResource(R.string.st_models_progress, t.folder, gb(t.doneBytes), gb(t.totalBytes)), fontSize = 12.sp)
                        LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
                        t.error?.let { Text(it, fontSize = 12.sp, color = if (t.stage == "failed") MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant) }
                    } else if (found.isNotEmpty()) {
                        Text(stringResource(R.string.st_models_note), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Box(
                            Modifier.fillMaxWidth().height(48.dp).clip(RoundedCornerShape(24.dp)).background(MaterialTheme.colorScheme.primary)
                                .clickable { state.studioFetchModels(pc, workflow, null, null) { started = true } },
                            contentAlignment = Alignment.Center,
                        ) { Text(stringResource(R.string.st_models_download, found.size, gb(found.sumOf { it.bytes })), color = MaterialTheme.colorScheme.onPrimary, fontWeight = FontWeight.SemiBold) }
                    }
                }
            }
        }
    }
}

private fun gb(bytes: ULong): String = if (bytes >= 1_000_000_000uL) "%.1f Go".format(bytes.toDouble() / 1e9) else "${bytes / 1_000_000uL} Mo"

@Composable
private fun StudioPill(text: String, on: Boolean, onClick: () -> Unit) {
    val color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
    Text(
        text, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal,
        color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
        modifier = Modifier.clip(RoundedCornerShape(14.dp)).border(1.dp, color, RoundedCornerShape(14.dp))
            .background(if (on) MaterialTheme.colorScheme.primary.copy(alpha = 0.12f) else MaterialTheme.colorScheme.surface)
            .clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 7.dp),
    )
}
