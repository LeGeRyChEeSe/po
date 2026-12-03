package dev.po.remote.ui

import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.media.MediaPlayer
import android.os.Build
import android.provider.MediaStore
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.po.remote.AppState
import dev.po.remote.R
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.po_mobile.StudioItemRec

/**
 * The Studio's player, the whole screen: the gallery's videos, images and sounds one after the
 * other (swiped, or the arrows), each with its own controls - play and pause, back and forward 5
 * seconds, the position, the speed - and kept on the phone in one touch.
 */
@Composable
internal fun MediaViewer(state: AppState, pc: String, items: List<StudioItemRec>, start: Int, onClose: () -> Unit) {
    val pager = rememberPagerState(initialPage = start.coerceIn(0, (items.size - 1).coerceAtLeast(0))) { items.size }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var removing by remember { mutableStateOf<StudioItemRec?>(null) }
    var sounding by remember { mutableStateOf<StudioItemRec?>(null) }
    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            HorizontalPager(pager, Modifier.fillMaxSize(), key = { items[it].path }) { page ->
                MediaPage(state, pc, items[page], active = pager.currentPage == page)
            }
            val item = items.getOrNull(pager.currentPage) ?: return@Box
            // The top: close, what it is, its place in the gallery.
            Row(Modifier.fillMaxWidth().statusBarsPadding().background(Color.Black.copy(alpha = 0.45f)).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = onClose) { Icon(Icons.Default.Close, stringResource(R.string.close), tint = Color.White) }
                Column(Modifier.weight(1f)) {
                    Text(item.prompt ?: item.name, color = Color.White, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text("${pager.currentPage + 1} / ${items.size} · ${item.name}", color = Color.White.copy(alpha = 0.7f), fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            // The bottom: previous and next, keep on the phone, add a sound, remove.
            Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().navigationBarsPadding().background(Color.Black.copy(alpha = 0.45f)).padding(horizontal = 12.dp, vertical = 8.dp)) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (pager.currentPage > 0) ActionPill("← " + stringResource(R.string.mv_previous)) { scope.launch { pager.animateScrollToPage(pager.currentPage - 1) } }
                    if (pager.currentPage < items.size - 1) ActionPill(stringResource(R.string.mv_next) + " →") { scope.launch { pager.animateScrollToPage(pager.currentPage + 1) } }
                    ActionPill(stringResource(R.string.mv_download), on = true) {
                        state.studioFile(pc, item.path) { f -> if (f != null) keepOnPhone(context, f, item) { state.toast = it } }
                    }
                    if (item.kind == "video") ActionPill(stringResource(R.string.st_add_sound)) { sounding = item }
                    ActionPill(stringResource(R.string.st_remove), color = MaterialTheme.colorScheme.error) { removing = item }
                }
            }
        }
    }
    removing?.let { item ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text(stringResource(R.string.st_remove_title)) },
            text = { Text(item.name) },
            confirmButton = { TextButton(onClick = { removing = null; state.studioRemove(pc, item.path); onClose() }) { Text(stringResource(R.string.st_remove), color = MaterialTheme.colorScheme.error) } },
            dismissButton = { TextButton(onClick = { removing = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    sounding?.let { item ->
        var heard by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { sounding = null },
            title = { Text(stringResource(R.string.st_add_sound)) },
            text = { OutlinedTextField(heard, { heard = it }, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.st_sound_heard)) }, placeholder = { Text(stringResource(R.string.st_sound_hint)) }) },
            confirmButton = { TextButton(onClick = { sounding = null; state.studioAddSound(pc, item.path, heard.trim()) }) { Text(stringResource(R.string.st_add_sound_go)) } },
            dismissButton = { TextButton(onClick = { sounding = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

/** One media of the player: fetched from the PC, then shown with what fits its kind. */
@Composable
private fun MediaPage(state: AppState, pc: String, item: StudioItemRec, active: Boolean) {
    var file by remember(item.path) { mutableStateOf<java.io.File?>(null) }
    var failed by remember(item.path) { mutableStateOf(false) }
    LaunchedEffect(item.path) { state.studioFile(pc, item.path) { f -> file = f; failed = f == null } }
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        val shown = file
        when {
            shown == null && failed -> Text(stringResource(R.string.st_cannot_play), color = Color.White)
            shown == null -> CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 2.dp, color = Color.White)
            item.kind == "image" -> {
                val bitmap = remember(shown) { android.graphics.BitmapFactory.decodeFile(shown.absolutePath) }
                if (bitmap != null) Image(bitmap.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
            }
            else -> Playable(shown, video = item.kind == "video", active = active)
        }
    }
}

/** A video or a sound, with its controls: it plays only while its page is the one shown. */
@Composable
private fun Playable(file: java.io.File, video: Boolean, active: Boolean) {
    var player by remember(file) { mutableStateOf<MediaPlayer?>(null) }
    var view by remember(file) { mutableStateOf<android.widget.VideoView?>(null) }
    var playing by remember(file) { mutableStateOf(false) }
    var position by remember(file) { mutableIntStateOf(0) }
    var length by remember(file) { mutableIntStateOf(0) }
    var speed by remember(file) { mutableFloatStateOf(1f) }
    var dragging by remember(file) { mutableStateOf<Float?>(null) }
    fun play(on: Boolean) {
        if (video) view?.let { if (on) it.start() else it.pause() } else player?.let { if (on) it.start() else it.pause() }
        playing = on
    }
    fun seek(ms: Int) {
        val to = ms.coerceIn(0, length.coerceAtLeast(0))
        if (video) view?.seekTo(to) else player?.seekTo(to)
        position = to
    }
    fun rate(s: Float) {
        speed = s
        runCatching { player?.let { p -> p.playbackParams = p.playbackParams.setSpeed(s); if (!playing) p.pause() } }
    }
    if (!video) DisposableEffect(file) {
        val p = MediaPlayer().apply { setDataSource(file.absolutePath); prepare(); isLooping = true }
        player = p
        length = p.duration
        onDispose { p.release() }
    }
    LaunchedEffect(active, player, view) {
        if (!active) play(false) else if (player != null) play(true)
    }
    LaunchedEffect(file, playing) {
        while (playing) {
            position = if (video) view?.currentPosition ?: 0 else player?.currentPosition ?: 0
            delay(200)
        }
    }
    Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.Center) {
        if (video) {
            AndroidView(
                factory = { context ->
                    android.widget.VideoView(context).apply {
                        setVideoPath(file.absolutePath)
                        setOnPreparedListener { p ->
                            player = p
                            p.isLooping = true
                            length = p.duration
                            runCatching { p.playbackParams = p.playbackParams.setSpeed(speed) }
                            if (active) { start(); playing = true }
                        }
                        setOnClickListener { play(!isPlaying) }
                        view = this
                    }
                },
                modifier = Modifier.fillMaxWidth().weight(1f),
            )
        } else {
            Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                Text("♫", color = Color.White, fontSize = 64.sp)
            }
        }
        // The controls, above the bottom bar.
        Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 180.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Slider(
                value = dragging ?: if (length > 0) position.toFloat() / length else 0f,
                onValueChange = { dragging = it },
                onValueChangeFinished = { dragging?.let { seek((it * length).toInt()) }; dragging = null },
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("${time(position)} / ${time(length)}", color = Color.White, fontSize = 12.sp, modifier = Modifier.weight(1f))
                ActionPill("⏪ 5 s") { seek(position - 5000) }
                Text("  ")
                ActionPill(if (playing) "⏸" else "▶", on = true) { play(!playing) }
                Text("  ")
                ActionPill("5 s ⏩") { seek(position + 5000) }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.mv_speed), color = Color.White.copy(alpha = 0.8f), fontSize = 12.sp)
                listOf(0.5f, 1f, 1.5f, 2f).forEach { s -> ActionPill(if (s == 1f) "1×" else "${s}×", on = speed == s) { rate(s) } }
            }
        }
    }
}

private fun time(ms: Int): String {
    val s = (ms / 1000).coerceAtLeast(0)
    return "%d:%02d".format(s / 60, s % 60)
}

/** Keeps a generated file on the phone: in Movies, Pictures or Music, under "Po". */
private fun keepOnPhone(context: Context, file: java.io.File, item: StudioItemRec, said: (String) -> Unit) {
    val ext = file.extension.lowercase()
    val (collection, folder, type) = when (item.kind) {
        "image" -> Triple(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "Pictures/Po", "image/$ext".replace("jpg", "jpeg"))
        "audio" -> Triple(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, "Music/Po", "audio/$ext")
        else -> Triple(MediaStore.Video.Media.EXTERNAL_CONTENT_URI, "Movies/Po", "video/$ext")
    }
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
        // Older phones: the system's sharing, where "Save" is one of the choices.
        val uri = androidx.core.content.FileProvider.getUriForFile(context, context.packageName + ".files", file)
        context.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType(type).putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION), null))
        return
    }
    val values = ContentValues().apply {
        put(MediaStore.MediaColumns.DISPLAY_NAME, item.name)
        put(MediaStore.MediaColumns.MIME_TYPE, type)
        put(MediaStore.MediaColumns.RELATIVE_PATH, folder)
    }
    val resolver = context.contentResolver
    val target = resolver.insert(collection, values)
    val ok = target != null && runCatching { resolver.openOutputStream(target)?.use { out -> file.inputStream().use { it.copyTo(out) } } }.isSuccess
    said(if (ok) context.getString(R.string.mv_kept, folder) else context.getString(R.string.mv_not_kept))
}
