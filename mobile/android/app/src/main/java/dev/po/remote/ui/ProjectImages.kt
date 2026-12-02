package dev.po.remote.ui

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import dev.po.remote.AppState
import dev.po.remote.R

/**
 * An image kept on the PC (a project's icon or background), cropped to fill [modifier]'s box; an
 * animated GIF plays. Nothing shows while it comes, or if the PC cannot give it.
 */
@Composable
internal fun PcImage(state: AppState, pc: String, path: String, modifier: Modifier, alpha: Float = 1f) {
    var shown by remember(path) { mutableStateOf<Any?>(null) }
    LaunchedEffect(pc, path) { state.imageAt(pc, path) { shown = it } }
    val still = shown as? android.graphics.Bitmap
    val animated = shown as? android.graphics.drawable.AnimatedImageDrawable
    when {
        still != null -> Image(still.asImageBitmap(), null, modifier, contentScale = ContentScale.Crop, alpha = alpha)
        animated != null -> AndroidView(
            factory = { context ->
                android.widget.ImageView(context).apply {
                    scaleType = android.widget.ImageView.ScaleType.CENTER_CROP
                    setImageDrawable(animated)
                    this.alpha = alpha
                    animated.start()
                }
            },
            modifier = modifier,
        )
    }
}

/**
 * A project's background behind its session: the top of the screen, fading into the theme so the
 * conversation reads as always; a faint wash of it lower down ties the screen together.
 */
@Composable
internal fun SessionBackdrop(state: AppState, pc: String, path: String, height: Dp = 300.dp) {
    val ground = MaterialTheme.colorScheme.background
    Box(Modifier.fillMaxWidth().height(height)) {
        PcImage(state, pc, path, Modifier.fillMaxSize(), alpha = 0.42f)
        Box(Modifier.fillMaxSize().background(Brush.verticalGradient(0f to ground.copy(alpha = 0.15f), 0.55f to ground.copy(alpha = 0.6f), 1f to ground)))
    }
}

/**
 * The icon and background of a project, each set from the phone or from the PC, or taken off;
 * after an import, the size that suits it beside the image's own (not to stretch it).
 */
@Composable
internal fun ProjectImagesEditor(state: AppState, pc: String, project: String, iconImage: String?, background: String?, onPcPicker: (String) -> Unit) {
    val context = LocalContext.current
    var kind by remember { mutableStateOf("icon") }
    var advice by remember { mutableStateOf<String?>(null) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        val bytes = runCatching { context.contentResolver.openInputStream(uri)?.use { it.readBytes() } }.getOrNull() ?: return@rememberLauncherForActivityResult
        val type = context.contentResolver.getType(uri).orEmpty()
        val ext = when {
            type.endsWith("gif") -> "gif"
            type.endsWith("png") -> "png"
            type.endsWith("webp") -> "webp"
            else -> "jpg"
        }
        state.projectImage(pc, project, kind, "image.$ext", bytes, null) { advice = adviceText(context, kind, it) }
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        listOf("icon" to stringResource(R.string.pi_icon), "background" to stringResource(R.string.pi_background)).forEach { (k, title) ->
            val current = if (k == "icon") iconImage else background
            Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                if (current != null) {
                    PcImage(state, pc, current, Modifier.padding(end = 10.dp).size(if (k == "icon") 44.dp else 30.dp, 44.dp).clip(RoundedCornerShape(10.dp)).border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(10.dp)))
                }
                Column(Modifier.weight(1f)) {
                    Text(title, fontWeight = FontWeight.SemiBold)
                    Text(stringResource(if (k == "icon") R.string.pi_icon_size else R.string.pi_background_size), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Chip(stringResource(R.string.pi_from_phone)) {
                    kind = k
                    pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                }
                Chip(stringResource(R.string.pi_from_pc)) { kind = k; onPcPicker(k) }
                if (current != null) Chip(stringResource(R.string.pi_remove), MaterialTheme.colorScheme.error) { state.projectImage(pc, project, k, "", null, null) { advice = null } }
            }
        }
        advice?.let { Text(it, fontSize = 13.sp, color = LocalPo.current.warn) }
    }
}

/** What the PC answered ("512x512 800x600"): the size that suits, the image's own, and whether it will be cropped. */
internal fun adviceText(context: android.content.Context, kind: String, answer: String): String {
    val parts = answer.split(' ')
    val want = parts.getOrNull(0).orEmpty()
    val own = parts.getOrNull(1)
    val pretty = { s: String -> s.replace("x", " × ") + " px" }
    val ratio = { s: String -> s.split('x').let { (it.getOrNull(0)?.toFloatOrNull() ?: 0f) / (it.getOrNull(1)?.toFloatOrNull() ?: 1f) } }
    val off = own != null && kotlin.math.abs(ratio(own) - ratio(want)) > 0.15f
    val name = context.getString(if (kind == "icon") R.string.pi_icon else R.string.pi_background)
    return when {
        off -> context.getString(R.string.pi_cropped, name, pretty(own!!), pretty(want))
        else -> context.getString(R.string.pi_saved, name, pretty(want))
    }
}

@Composable
private fun Chip(text: String, color: Color = MaterialTheme.colorScheme.primary, onClick: () -> Unit) {
    Text(
        text,
        Modifier.clip(RoundedCornerShape(12.dp)).border(1.dp, color.copy(alpha = 0.5f), RoundedCornerShape(12.dp)).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 8.dp),
        color = color, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
    )
}

/** Two spellings of one folder of the PC (Windows: case and separators do not matter). */
internal fun sameFolder(a: String, b: String): Boolean =
    a.trimEnd('\\', '/').replace('\\', '/').equals(b.trimEnd('\\', '/').replace('\\', '/'), ignoreCase = true)
