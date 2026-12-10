package dev.po.remote.ui

import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.media.MediaPlayer
import android.os.Build
import android.provider.MediaStore
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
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
 * other (swiped, or the side arrows), the media edge to edge under two veils - its name and its
 * actions at the top (keep on the phone, add a sound, remove: icons, as a photo app has them),
 * its transport at the bottom (the position, back and forward 5 s, play in the middle, the
 * speed). A touch on the media hides them or brings them back; they go by themselves while a
 * video plays.
 */
@Composable
internal fun MediaViewer(state: AppState, pc: String, items: List<StudioItemRec>, start: Int, onClose: () -> Unit) {
    val pager = rememberPagerState(initialPage = start.coerceIn(0, (items.size - 1).coerceAtLeast(0))) { items.size }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var removing by remember { mutableStateOf<StudioItemRec?>(null) }
    var sounding by remember { mutableStateOf<StudioItemRec?>(null) }
    var chrome by remember { mutableStateOf(true) }
    var touched by remember { mutableIntStateOf(0) }
    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            HorizontalPager(pager, Modifier.fillMaxSize(), key = { items[it].path }) { page ->
                MediaPage(
                    state, pc, items[page],
                    active = pager.currentPage == page,
                    chrome = chrome,
                    onToggle = { chrome = !chrome; touched++ },
                    onUsed = { touched++ },
                    onPlaying = { playing -> if (playing) touched++ else chrome = true },
                )
            }
            // While a video plays, the controls step aside after a while without a touch.
            LaunchedEffect(touched, chrome) {
                if (chrome) {
                    delay(3500)
                    if (items.getOrNull(pager.currentPage)?.kind == "video") chrome = false
                }
            }
            val item = items.getOrNull(pager.currentPage) ?: return@Box
            // The top: close, what it is, its place in the gallery; its actions.
            AnimatedVisibility(chrome, Modifier.align(Alignment.TopCenter), enter = fadeIn(), exit = fadeOut()) {
                Row(
                    Modifier.fillMaxWidth()
                        .background(Brush.verticalGradient(listOf(Color.Black.copy(alpha = 0.75f), Color.Transparent)))
                        .statusBarsPadding()
                        .padding(start = 8.dp, end = 8.dp, top = 6.dp, bottom = 28.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    GlassButton(Icons.Default.Close, stringResource(R.string.close), onClick = onClose)
                    Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                        Text(item.prompt ?: item.name, color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text("${pager.currentPage + 1} / ${items.size}  ·  ${item.name}", color = Color.White.copy(alpha = 0.65f), fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    GlassButton(PoIcons.Download, stringResource(R.string.mv_download)) {
                        state.studioFile(pc, item.path) { f -> if (f != null) keepOnPhone(context, f, item) { state.toast = it } }
                    }
                    if (item.kind == "video") {
                        Spacer(Modifier.width(8.dp))
                        GlassButton(PoIcons.MusicNote, stringResource(R.string.st_add_sound)) { sounding = item }
                    }
                    Spacer(Modifier.width(8.dp))
                    GlassButton(Icons.Default.Delete, stringResource(R.string.st_remove), tint = Color(0xFFFF8A80)) { removing = item }
                }
            }
            // The neighbours, a touch away on the sides (a swipe does it too).
            if (chrome && pager.currentPage > 0) {
                GlassButton(PoIcons.Chevron, stringResource(R.string.mv_previous), Modifier.align(Alignment.CenterStart).padding(start = 8.dp), rotation = 180f) {
                    scope.launch { pager.animateScrollToPage(pager.currentPage - 1) }
                }
            }
            if (chrome && pager.currentPage < items.size - 1) {
                GlassButton(PoIcons.Chevron, stringResource(R.string.mv_next), Modifier.align(Alignment.CenterEnd).padding(end = 8.dp)) {
                    scope.launch { pager.animateScrollToPage(pager.currentPage + 1) }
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

/** A round, translucent button over the media: an icon, nothing else. */
@Composable
private fun GlassButton(
    icon: ImageVector,
    label: String,
    modifier: Modifier = Modifier,
    size: Dp = 42.dp,
    tint: Color = Color.White,
    rotation: Float = 0f,
    onClick: () -> Unit,
) {
    Surface(onClick = onClick, shape = CircleShape, color = Color.White.copy(alpha = 0.14f), modifier = modifier.size(size)) {
        Box(contentAlignment = Alignment.Center) {
            Icon(icon, label, Modifier.size(size * 0.5f).rotate(rotation), tint = tint)
        }
    }
}

/** One media of the player: fetched from the PC, then shown with what fits its kind. */
@Composable
private fun MediaPage(
    state: AppState,
    pc: String,
    item: StudioItemRec,
    active: Boolean,
    chrome: Boolean,
    onToggle: () -> Unit,
    onUsed: () -> Unit,
    onPlaying: (Boolean) -> Unit,
) {
    var file by remember(item.path) { mutableStateOf<java.io.File?>(null) }
    var failed by remember(item.path) { mutableStateOf(false) }
    LaunchedEffect(item.path) { state.studioFile(pc, item.path) { f -> file = f; failed = f == null } }
    val tap = Modifier.clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onToggle)
    Box(Modifier.fillMaxSize().then(tap), contentAlignment = Alignment.Center) {
        val shown = file
        when {
            shown == null && failed -> Text(stringResource(R.string.st_cannot_play), color = Color.White.copy(alpha = 0.8f))
            shown == null -> CircularProgressIndicator(Modifier.size(30.dp), strokeWidth = 2.dp, color = Color.White)
            item.kind == "image" -> {
                val bitmap = remember(shown) { android.graphics.BitmapFactory.decodeFile(shown.absolutePath) }
                if (bitmap != null) Image(bitmap.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
            }
            else -> Playable(shown, video = item.kind == "video", active = active, chrome = chrome, onToggle = onToggle, onUsed = onUsed, onPlaying = onPlaying)
        }
    }
}

/** A video or a sound, with its transport: it plays only while its page is the one shown. */
@Composable
private fun Playable(
    file: java.io.File,
    video: Boolean,
    active: Boolean,
    chrome: Boolean,
    onToggle: () -> Unit,
    onUsed: () -> Unit,
    onPlaying: (Boolean) -> Unit,
) {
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
        onPlaying(on)
    }
    fun seek(ms: Int) {
        val to = ms.coerceIn(0, length.coerceAtLeast(0))
        if (video) view?.seekTo(to) else player?.seekTo(to)
        position = to
        onUsed()
    }
    fun rate(s: Float) {
        speed = s
        runCatching { player?.let { p -> p.playbackParams = p.playbackParams.setSpeed(s); if (!playing) p.pause() } }
        onUsed()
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
    Box(Modifier.fillMaxSize()) {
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
                            if (active) { start(); playing = true; onPlaying(true) }
                        }
                        // A touch on the picture shows or hides the controls, as on the photos.
                        setOnClickListener { onToggle() }
                        view = this
                    }
                },
                modifier = Modifier.fillMaxSize(),
            )
        } else {
            Surface(shape = CircleShape, color = Color.White.copy(alpha = 0.08f), modifier = Modifier.align(Alignment.Center).size(140.dp)) {
                Box(contentAlignment = Alignment.Center) { Icon(PoIcons.MusicNote, null, Modifier.size(64.dp), tint = Color.White.copy(alpha = 0.85f)) }
            }
        }
        // The transport, over a veil at the bottom.
        AnimatedVisibility(chrome, Modifier.align(Alignment.BottomCenter), enter = fadeIn(), exit = fadeOut()) {
            Column(
                Modifier.fillMaxWidth()
                    .background(Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.8f))))
                    .navigationBarsPadding()
                    .padding(start = 20.dp, end = 20.dp, top = 36.dp, bottom = 16.dp),
            ) {
                Slider(
                    value = dragging ?: if (length > 0) position.toFloat() / length else 0f,
                    onValueChange = { dragging = it; onUsed() },
                    onValueChangeFinished = { dragging?.let { seek((it * length).toInt()) }; dragging = null },
                    colors = SliderDefaults.colors(thumbColor = Color.White, activeTrackColor = Color.White, inactiveTrackColor = Color.White.copy(alpha = 0.25f)),
                )
                Row(Modifier.fillMaxWidth()) {
                    Text(time(dragging?.let { (it * length).toInt() } ?: position), color = Color.White.copy(alpha = 0.8f), fontSize = 12.sp, modifier = Modifier.weight(1f))
                    Text(time(length), color = Color.White.copy(alpha = 0.8f), fontSize = 12.sp)
                }
                Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    // Balances the speed on the right, so that play stays in the middle.
                    Spacer(Modifier.width(56.dp))
                    Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(24.dp, Alignment.CenterHorizontally), verticalAlignment = Alignment.CenterVertically) {
                        Skip(PoIcons.Rewind) { seek(position - 5000) }
                        Surface(onClick = { play(!playing) }, shape = CircleShape, color = Color.White, modifier = Modifier.size(64.dp)) {
                            Box(contentAlignment = Alignment.Center) {
                                Icon(if (playing) PoIcons.Pause else PoIcons.Play, null, Modifier.size(32.dp), tint = Color.Black)
                            }
                        }
                        Skip(PoIcons.Forward) { seek(position + 5000) }
                    }
                    // The speed: one touch for the next (0.5×, 1×, 1.5×, 2×).
                    val speeds = listOf(0.5f, 1f, 1.5f, 2f)
                    Surface(
                        onClick = { rate(speeds[(speeds.indexOf(speed) + 1) % speeds.size]) },
                        shape = RoundedCornerShape(12.dp),
                        color = Color.White.copy(alpha = if (speed == 1f) 0.12f else 0.28f),
                        modifier = Modifier.width(56.dp),
                    ) {
                        Text(
                            if (speed % 1f == 0f) "${speed.toInt()}×" else "$speed×",
                            Modifier.padding(vertical = 8.dp),
                            color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
                            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                        )
                    }
                }
            }
        }
    }
}

/** Back or forward 5 seconds: the arrows, and the 5 under them. */
@Composable
private fun Skip(icon: ImageVector, onClick: () -> Unit) {
    Column(
        Modifier.clip(CircleShape).clickable(onClick = onClick).padding(6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(icon, null, Modifier.size(28.dp), tint = Color.White)
        Text("5 s", color = Color.White.copy(alpha = 0.7f), fontSize = 10.sp)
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
