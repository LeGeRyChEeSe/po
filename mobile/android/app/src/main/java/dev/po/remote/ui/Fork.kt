package dev.po.remote.ui

import android.os.Build
import android.view.HapticFeedbackConstants
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.po.remote.R

/** How far the finger slides up to branch. */
private val PULL = 110.dp

/**
 * The branch action under an answer: slid up, it starts a new conversation from here. The ring
 * fills as the finger rises, with a light tick at each third and a firm one when it holds; the
 * finger coming back down, or let go before, does nothing. A tap asks the same in a dialog - the
 * button equivalent of the gesture.
 */
@Composable
internal fun ForkAction(onFork: () -> Unit) {
    val view = LocalView.current
    val fork by rememberUpdatedState(onFork)
    var pull by remember { mutableFloatStateOf(0f) }
    var ticks by remember { mutableIntStateOf(0) }
    var asking by remember { mutableStateOf(false) }
    val full = with(LocalDensity.current) { PULL.toPx() }
    val ring = MaterialTheme.colorScheme.primary
    val track = MaterialTheme.colorScheme.surfaceContainerHighest
    val label = stringResource(R.string.fork)
    Box(
        Modifier
            .size(36.dp)
            .clip(CircleShape)
            .pointerInput(Unit) {
                detectVerticalDragGestures(
                    onDragStart = { pull = 0f; ticks = 0 },
                    onDragCancel = { pull = 0f; ticks = 0 },
                    onDragEnd = {
                        if (pull >= 1f) fork()
                        pull = 0f
                        ticks = 0
                    },
                ) { change, dy ->
                    change.consume()
                    pull = (pull - dy / full).coerceIn(0f, 1f)
                    val reached = (pull * 3f).toInt().coerceAtMost(3)
                    if (reached > ticks) {
                        view.performHapticFeedback(
                            if (reached == 3) (if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.LONG_PRESS)
                            else HapticFeedbackConstants.CLOCK_TICK,
                        )
                    }
                    ticks = reached
                }
            }
            .clickable { asking = true },
        contentAlignment = Alignment.Center,
    ) {
        if (pull > 0f) {
            Canvas(Modifier.size(30.dp)) {
                val stroke = 2.5.dp.toPx()
                drawArc(track, -90f, 360f, false, style = Stroke(stroke))
                drawArc(ring, -90f, 360f * pull, false, style = Stroke(stroke, cap = StrokeCap.Round))
            }
        }
        Icon(
            PoIcons.Fork, label,
            Modifier.size(18.dp).graphicsLayer { translationY = -pull * 6.dp.toPx() },
            tint = if (pull >= 1f) ring else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    if (asking) {
        AlertDialog(
            onDismissRequest = { asking = false },
            title = { Text(stringResource(R.string.fork_title)) },
            text = { Text(stringResource(R.string.fork_hint)) },
            confirmButton = { TextButton(onClick = { asking = false; fork() }) { Text(stringResource(R.string.fork_go)) } },
            dismissButton = { TextButton(onClick = { asking = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
