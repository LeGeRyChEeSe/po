package dev.po.remote.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.layout
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import kotlin.math.min
import kotlin.math.roundToInt

/** How long a fold takes to open or to close, whatever it holds. */
internal const val FOLD_MS = 220

/** What a long text shows while its fold moves: enough to fill the screen, quick to lay out. */
internal const val PREVIEW_CHARS = 1600

private val PREVIEW_CAP = 380.dp

/**
 * A fold that opens and closes in [FOLD_MS], whether it holds one line or ten thousand characters.
 * While it moves it shows a preview ([content] gets `true`: a long text is cut to
 * [PREVIEW_CHARS]) whose height, capped, grows or shrinks over the whole duration; once open, the
 * full content takes its place. Laying out a long text never delays the start.
 */
@Composable
internal fun Reveal(open: Boolean, modifier: Modifier = Modifier, content: @Composable (preview: Boolean) -> Unit) {
    var shown by remember { mutableStateOf(open) }
    var settled by remember { mutableStateOf(open) }
    val progress = remember { Animatable(if (open) 1f else 0f) }
    LaunchedEffect(open) {
        if (open) {
            shown = true
            settled = false
            progress.snapTo(0f)
            progress.animateTo(1f, tween(FOLD_MS, easing = FastOutSlowInEasing))
            settled = true
        } else if (shown) {
            settled = false
            progress.snapTo(1f)
            progress.animateTo(0f, tween(FOLD_MS, easing = FastOutSlowInEasing))
            shown = false
        }
    }
    if (!shown) return
    val moving = if (settled) Modifier else Modifier
        .clipToBounds()
        .graphicsLayer { alpha = 0.35f + 0.65f * progress.value }
        .layout { measurable, constraints ->
            val placeable = measurable.measure(constraints.copy(minHeight = 0, maxHeight = Constraints.Infinity))
            val target = min(placeable.height, PREVIEW_CAP.roundToPx())
            val height = (target * progress.value).roundToInt()
            layout(placeable.width, height) { placeable.place(0, 0) }
        }
    Box(modifier.then(moving)) { content(!settled) }
}

/** [text] as a fold shows it while it moves. */
internal fun previewOf(text: String, preview: Boolean): String = if (preview && text.length > PREVIEW_CHARS) text.take(PREVIEW_CHARS) else text
