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
import dev.po.remote.Screen
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import kotlinx.coroutines.delay
import uniffi.po_mobile.StudioItemRec
import uniffi.po_mobile.StudioRec

private enum class StudioTab { Generate, Gallery, Models, Workflows }

/**
 * The Studio: what Po generates on the PC (videos, images, sounds) - a new generation with all its
 * settings, the gallery and its player, the models ComfyUI reads, the workflows (made with Po
 * too) - its tabs in a bar at the bottom; ComfyUI itself has its engine page.
 */
@Composable
fun StudioScreen(state: AppState) {
    val pc = state.pcs.firstOrNull { it.reachable }?.id
    var tab by remember { mutableStateOf(StudioTab.Generate) }
    var viewing by remember { mutableStateOf<Int?>(null) }
    val studio = state.studio
    LaunchedEffect(pc) { pc?.let { state.loadStudio(it) } }
    // While a generation runs (from here or from a session), it is followed as it goes; the
    // gallery comes back when it is over. A PC without the live view gives its job's last line.
    val running = studio?.job?.let { !it.done } == true
    val live = state.studioLive
    val following = running || (live != null && !live.done)
    FollowStudioLive(state, pc, following)
    LaunchedEffect(pc) { pc?.let { state.pollStudioLive(it) } }
    LaunchedEffect(live?.done, live?.job) { if (live?.done == true && pc != null) state.loadStudio(pc) }
    LaunchedEffect(running, pc, live == null) {
        while (running && live == null && pc != null) {
            delay(3000)
            state.loadStudio(pc)
        }
    }
    // Come from a session's generation: its player, on that media, as soon as the gallery has it.
    LaunchedEffect(studio, state.studioFocus) {
        val focus = state.studioFocus ?: return@LaunchedEffect
        val gallery = studio?.gallery ?: return@LaunchedEffect
        tab = StudioTab.Gallery
        val at = gallery.indexOfFirst { sameFile(it.path, focus) }
        if (at >= 0) viewing = at
        state.studioFocus = null
    }
    BackHandler { state.back() }
    Ground {
        Box(Modifier.fillMaxSize()) {
            DotSky()
            Column(Modifier.fillMaxSize().statusBarsPadding()) {
                PageTop(stringResource(R.string.st_title), onBack = { state.back() }) {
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
                // What the phone kept shows at once; the bar while the PC says it again.
                if (state.studioLoading) LinearProgressIndicator(Modifier.fillMaxWidth().padding(horizontal = 16.dp).clip(RoundedCornerShape(2.dp)))
                ComfyLine(state, studio)
                if (!studio.setUp) {
                    Text(stringResource(R.string.st_not_set_up), Modifier.padding(20.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                    return@Column
                }
                Box(Modifier.weight(1f).fillMaxWidth().padding(top = 8.dp)) {
                    when (tab) {
                        StudioTab.Generate -> GenerateTab(state, pc, studio) { tab = StudioTab.Gallery }
                        StudioTab.Gallery -> GalleryTab(state, pc, studio) { viewing = it }
                        StudioTab.Models -> ModelsTab(studio)
                        StudioTab.Workflows -> WorkflowsTab(state, pc, studio)
                    }
                }
                // The tabs, at the bottom.
                NavigationBar(containerColor = MaterialTheme.colorScheme.surfaceContainer) {
                    StudioTab.entries.forEach { t ->
                        val (label, icon) = when (t) {
                            StudioTab.Generate -> stringResource(R.string.st_generate) to PoIcons.Studio
                            StudioTab.Gallery -> stringResource(R.string.st_gallery, studio.gallery.size) to PoIcons.Image
                            StudioTab.Models -> stringResource(R.string.st_models) to PoIcons.Hardware
                            StudioTab.Workflows -> stringResource(R.string.st_workflows) to PoIcons.File
                        }
                        NavigationBarItem(selected = tab == t, onClick = { tab = t }, icon = { Icon(icon, null) }, label = { Text(label, fontSize = 11.sp, maxLines = 1) })
                    }
                }
            }
        }
    }
    viewing?.let { at -> MediaViewer(state, pc ?: return, studio?.gallery.orEmpty(), at) { viewing = null } }
}

/** Two paths of the PC naming the same file (the separators and the case of Windows aside). */
internal fun sameFile(a: String, b: String): Boolean = a.replace('\\', '/').equals(b.replace('\\', '/'), ignoreCase = true)

/** ComfyUI in one line: ready or not, its version and whether Po supports it; its page a touch away. */
@Composable
private fun ComfyLine(state: AppState, studio: StudioRec) {
    val (text, color) = when {
        !studio.setUp -> stringResource(R.string.st_comfy_none) to MaterialTheme.colorScheme.error
        studio.comfyRunning -> stringResource(R.string.st_comfy_running) to LocalPo.current.ok
        studio.comfyReady -> stringResource(R.string.st_comfy_ready) to MaterialTheme.colorScheme.onSurfaceVariant
        else -> stringResource(R.string.st_comfy_broken) to MaterialTheme.colorScheme.error
    }
    CutCard(color.copy(alpha = 0.6f), Modifier.padding(horizontal = 16.dp), onClick = { state.go(Screen.Engine("comfyui")) }) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("ComfyUI \u00B7 $text", fontWeight = FontWeight.SemiBold, color = color, fontSize = 14.sp)
                val bits = listOfNotNull(studio.comfyVersion, studio.gpu?.let { stringResource(R.string.st_gpu, it) })
                if (bits.isNotEmpty()) Text(bits.joinToString(" \u00B7 "), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Text(stringResource(R.string.st_comfy_manage) + " \u203A", fontSize = 13.sp, color = MaterialTheme.colorScheme.primary)
        }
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
    // Every setting: the workflow's own unless chosen (null).
    var seconds by remember { mutableStateOf<String?>(null) }
    var size by remember { mutableStateOf<String?>(null) }
    var steps by remember { mutableStateOf<String?>(null) }
    var cfg by remember { mutableStateOf<String?>(null) }
    var seed by remember { mutableStateOf<String?>(null) }
    var fps by remember { mutableStateOf<String?>(null) }
    val swaps = remember(workflow) { androidx.compose.runtime.mutableStateMapOf<String, String>() }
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
        val live = state.studioLive
        if (live != null && (!live.done || live.error != null)) item {
            StudioLiveCard(state, live)
        } else if (job != null && (!job.done || job.error != null)) item {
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
        // What to make.
        item {
            CutCard(MaterialTheme.colorScheme.primary) {
                Overline(stringResource(R.string.st_what))
                OutlinedTextField(prompt, { prompt = it }, modifier = Modifier.fillMaxWidth(), minLines = 3, label = { Text(stringResource(R.string.st_prompt)) })
                OutlinedTextField(negative, { negative = it }, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.st_negative)) })
                if (chosen?.needsImage == true || chosen?.takesImage == true) {
                    Row(Modifier.padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                        val shown = image?.let { remember(it) { android.graphics.BitmapFactory.decodeByteArray(it, 0, it.size) } }
                        if (shown != null) {
                            Image(shown.asImageBitmap(), null, Modifier.size(72.dp).clip(RoundedCornerShape(10.dp)), contentScale = ContentScale.Crop)
                            Spacer(Modifier.width(10.dp))
                        }
                        ActionPill(stringResource(if (image == null) R.string.st_pick_image else R.string.st_change_image)) {
                            pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                        }
                    }
                    Text(stringResource(if (chosen.needsImage) R.string.st_needs_image else R.string.st_takes_image), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        // With which workflow, and which models.
        item {
            CutCard(MaterialTheme.colorScheme.outlineVariant) {
                Overline(stringResource(R.string.st_workflow))
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    studio.workflows.forEach { w -> ActionPill(w.name.replace('_', ' '), on = workflow == w.name) { workflow = w.name } }
                }
                chosen?.takeIf { it.missing.isNotEmpty() }?.let { Text(stringResource(R.string.st_missing, it.missing.size), fontSize = 12.sp, color = LocalPo.current.warn) }
                chosen?.slots?.filter { it.choices.size > 1 }?.forEach { slot ->
                    Text(slot.kind.replace('_', ' '), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp))
                    Row(Modifier.padding(top = 4.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        val current = swaps[slot.file] ?: slot.file
                        slot.choices.forEach { c ->
                            ActionPill(c.substringAfterLast('/').substringAfterLast('\\'), on = current.substringAfterLast('/').substringAfterLast('\\') == c.substringAfterLast('/').substringAfterLast('\\')) {
                                if (c.substringAfterLast('/') == slot.file.substringAfterLast('/')) swaps.remove(slot.file) else swaps[slot.file] = c
                            }
                        }
                    }
                }
            }
        }
        // Its settings: the workflow's own, values proposed, the user's own.
        if (chosen != null) item {
            CutCard(MaterialTheme.colorScheme.outlineVariant) {
                Overline(stringResource(R.string.st_settings))
                val isVideo = chosen.kind == "video"
                val ownFps = chosen.fps ?: 16f
                if (isVideo) {
                    val ownSeconds = chosen.frames?.let { ((it.toInt() - 1) / ownFps).toInt().coerceAtLeast(1) }
                    OptionRow(state, "seconds", stringResource(R.string.st_length), ownSeconds?.let { "$it s" }, listOf("3", "5", "8").filter { it != ownSeconds?.toString() }, seconds, "6", valid = { it.toFloatOrNull()?.let { s -> s in 0.5f..60f } == true }, shown = { "$it s" }) { seconds = it }
                }
                val w = chosen.width
                val h = chosen.height
                if (w != null && h != null) {
                    val presets = listOf("${w * 2u / 3u / 16u * 16u}x${h * 2u / 3u / 16u * 16u}", "${w * 4u / 3u / 16u * 16u}x${h * 4u / 3u / 16u * 16u}")
                    OptionRow(state, "size", stringResource(R.string.st_size), "${w}\u00D7${h}", presets, size, "1024x576", numeric = false,
                        valid = { v -> v.lowercase().split('x', '\u00D7', '*').mapNotNull { it.trim().toIntOrNull() }.let { it.size == 2 && it.all { d -> d in 64..4096 } } },
                        shown = { it.replace("x", "\u00D7") }) { size = it }
                }
                chosen.steps?.let { own -> OptionRow(state, "steps", stringResource(R.string.st_steps), "$own", listOf("4", "8", "20", "30"), steps, "12", valid = { it.toIntOrNull() in 1..200 }) { steps = it } }
                chosen.cfg?.let { own -> OptionRow(state, "cfg", stringResource(R.string.st_cfg), (if (own % 1f == 0f) own.toInt().toString() else own.toString()), listOf("1", "3.5", "5", "7").filter { it.toFloat() != own }, cfg, "4.5", valid = { it.replace(',', '.').toFloatOrNull()?.let { c -> c in 0f..30f } == true }) { cfg = it } }
                if (isVideo) OptionRow(state, "fps", stringResource(R.string.st_fps), "%.0f".format(ownFps), listOf("16", "24", "30"), fps, "25", valid = { it.toIntOrNull() in 1..120 }) { fps = it }
                OptionRow(state, "seed", stringResource(R.string.st_seed), stringResource(R.string.st_seed_random), emptyList(), seed, "123456", valid = { it.toULongOrNull() != null }) { seed = it }
                if (isVideo) {
                    Text(stringResource(R.string.st_sound), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp))
                    Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        ActionPill(stringResource(R.string.st_sound_off), on = !withSound) { withSound = false }
                        ActionPill(stringResource(R.string.st_sound_on), on = withSound) { withSound = true }
                    }
                    if (withSound) OutlinedTextField(
                        heard, { heard = it }, modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
                        label = { Text(stringResource(R.string.st_sound_heard)) }, placeholder = { Text(stringResource(R.string.st_sound_hint)) },
                    )
                }
                Text(stringResource(R.string.st_longer_note), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
            }
        }
        item {
            val ready = prompt.isNotBlank() && (chosen?.needsImage != true || image != null) && job?.done != false
            Box(
                Modifier.fillMaxWidth().height(50.dp).clip(RoundedCornerShape(25.dp))
                    .background(if (ready) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHighest)
                    .clickable(enabled = ready) {
                        val dims = size?.lowercase()?.split('x', '\u00D7', '*')?.mapNotNull { it.trim().toUIntOrNull() }?.takeIf { it.size == 2 }?.let { it[0] to it[1] }
                        val tuning = uniffi.po_mobile.StudioTuningRec(
                            steps = steps?.toUIntOrNull(),
                            cfg = cfg,
                            seed = seed?.toULongOrNull(),
                            fps = fps?.toUIntOrNull(),
                            models = swaps.map { (from, to) -> uniffi.po_mobile.StudioSwapRec(from, to) },
                        )
                        state.studioGenerate(pc, prompt.trim(), negative.trim().ifBlank { null }, workflow, image, imageName, dims, seconds?.toFloatOrNull()?.let { kotlin.math.round(it).toUInt() }, if (withSound) heard.trim() else null, tuning)
                    },
                contentAlignment = Alignment.Center,
            ) { Text(stringResource(R.string.st_go), color = if (ready) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant, fontWeight = FontWeight.SemiBold) }
            Text(stringResource(R.string.st_engine_note), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp, bottom = 24.dp))
        }
    }
}

@Composable
private fun GalleryTab(state: AppState, pc: String, studio: StudioRec, onPlay: (Int) -> Unit) {
    if (studio.gallery.isEmpty()) {
        Text(stringResource(R.string.st_gallery_empty), Modifier.padding(20.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    LazyVerticalGrid(GridCells.Fixed(2), Modifier.fillMaxSize().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(studio.gallery.size, key = { studio.gallery[it].path }) { i ->
            val item = studio.gallery[i]
            Column(Modifier.clip(CardShape).background(MaterialTheme.colorScheme.surfaceContainer).clickable { onPlay(i) }) {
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
        item {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                // A session of its own makes the workflow with the user, tests it and adds it.
                ActionPill(stringResource(R.string.st_make_with_po), on = true) { state.newSession(pc, studio.workflowsDir, context.getString(R.string.st_make_prompt)) }
                ActionPill(stringResource(R.string.st_import)) { open.launch(arrayOf("application/json", "text/plain", "*/*")) }
            }
        }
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
        item { Hint(stringResource(R.string.st_workflows_short), stringResource(R.string.st_workflows_hint), Modifier.padding(vertical = 12.dp)) }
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
                        Hint(stringResource(R.string.st_models_short), stringResource(R.string.st_models_note))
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
