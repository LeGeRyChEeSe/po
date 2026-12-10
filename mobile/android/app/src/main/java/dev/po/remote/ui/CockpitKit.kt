package dev.po.remote.ui

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.draw.drawBehind
import kotlinx.coroutines.launch
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.Icon
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.CutCornerShape
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/* The cockpit's look: cards with their top-right corner cut, a dotted sky behind, one colour per
 * meaning (amber: needs you; the theme's primary: working; violet: Po Labs; green: fine). */

/** The shape of every card of the app: the cockpit's, its top-right corner cut. */
internal val CardShape = CutCornerShape(topEnd = 14.dp)

/** Po Labs' colour, the same in every theme. */
@Composable
internal fun labsColor(): Color = if (MaterialTheme.colorScheme.background.luminance() < 0.5f) Color(0xFFA98BFF) else Color(0xFF6A45E0)

private fun Color.luminance(): Float = 0.2126f * red + 0.7152f * green + 0.0722f * blue

/** A cockpit card: the top-right corner cut, a fine edge in the card's colour. */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
internal fun CutCard(
    edge: Color,
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    background: Color? = null,
    onLongClick: (() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val shape = CardShape
    CompositionLocalProvider(LocalContentColor provides MaterialTheme.colorScheme.onSurface) {
        Column(
            modifier
                .fillMaxWidth()
                .clip(shape)
                .background(background ?: MaterialTheme.colorScheme.surfaceContainer)
                .border(1.dp, edge.copy(alpha = 0.55f), shape)
                .then(
                    when {
                        onLongClick != null -> Modifier.combinedClickable(onClick = onClick ?: {}, onLongClick = onLongClick)
                        onClick != null -> Modifier.clickable(onClick = onClick)
                        else -> Modifier
                    },
                )
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
            content = content,
        )
    }
}

/**
 * The ground of a whole screen drawn without a Scaffold: the theme's background, and the text
 * colour that goes on it. Without it, a text with no colour of its own is black - unreadable on a
 * dark theme (seen on the cockpit's titles, 2026-12-02).
 */
@Composable
internal fun Ground(content: @Composable () -> Unit) {
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background, contentColor = MaterialTheme.colorScheme.onBackground, content = content)
}

/** A small capital label above a group: "À TOI", "EN COURS". */
@Composable
internal fun Overline(text: String, color: Color = MaterialTheme.colorScheme.onSurfaceVariant, modifier: Modifier = Modifier) {
    Text(text.uppercase(), modifier, color = color, fontSize = 12.sp, fontWeight = FontWeight.Bold, letterSpacing = 0.8.sp)
}

/** The dotted sky behind the cockpit. */
@Composable
internal fun DotSky() {
    val dot = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f)
    Canvas(Modifier.fillMaxSize()) {
        val step = 22.dp.toPx()
        val r = 1.1.dp.toPx()
        var y = step / 2
        while (y < size.height) {
            var x = step / 2
            while (x < size.width) {
                drawCircle(dot, r, Offset(x, y))
                x += step
            }
            y += step
        }
    }
}

/** A dot that breathes while something works. */
@Composable
internal fun LiveDot(color: Color, size: Dp = 9.dp, alive: Boolean = true) {
    val t = rememberInfiniteTransition(label = "live")
    val a by t.animateFloat(0.35f, 1f, infiniteRepeatable(tween(850), RepeatMode.Reverse), label = "a")
    Box(Modifier.size(size).alpha(if (alive) a else 1f).clip(CircleShape).background(color))
}

/** Where Po Labs is in a change: read, change, build, check, to try. */
@Composable
internal fun StageTrack(stages: List<String>, at: Int, color: Color, alive: Boolean) {
    Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.Top) {
        stages.forEachIndexed { i, stage ->
            Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally) {
                val done = i < at
                val now = i == at
                Box(
                    Modifier.fillMaxWidth().padding(horizontal = 2.dp).height(4.dp).clip(CircleShape)
                        .background(if (done || now) color else MaterialTheme.colorScheme.surfaceContainerHighest),
                ) {
                    if (now && alive) LiveBar(color)
                }
                Spacer(Modifier.height(4.dp))
                Text(
                    stage, fontSize = 11.sp, maxLines = 1, textAlign = TextAlign.Center,
                    color = if (now) color else MaterialTheme.colorScheme.onSurfaceVariant,
                    fontWeight = if (now) FontWeight.SemiBold else FontWeight.Normal,
                )
            }
        }
    }
}

@Composable
private fun LiveBar(color: Color) {
    val t = rememberInfiniteTransition(label = "bar")
    val x by t.animateFloat(0f, 1f, infiniteRepeatable(tween(1100)), label = "x")
    Canvas(Modifier.fillMaxSize()) {
        val w = size.width * 0.3f
        drawRect(Color.White.copy(alpha = 0.45f), Offset((size.width + w) * x - w, 0f), Size(w, size.height))
    }
}

/**
 * One gauge for one part of the PC, minimal: the outer ring is how full it is (memory), the inner
 * arc how busy (load), the centre dot its temperature; no numbers - they come on touch.
 */
@Composable
internal fun Gauge(label: String, full: Float, load: Float?, tempC: Int?, modifier: Modifier = Modifier, onClick: (() -> Unit)? = null) {
    val track = MaterialTheme.colorScheme.surfaceContainerHighest
    val ok = LocalPo.current.ok
    val warn = LocalPo.current.warn
    val bad = MaterialTheme.colorScheme.error
    val busy = MaterialTheme.colorScheme.primary
    val fullColor = when {
        full >= 0.92f -> bad
        full >= 0.75f -> warn
        else -> ok
    }
    val tempColor = when {
        tempC == null -> null
        tempC >= 83 -> bad
        tempC >= 72 -> warn
        else -> ok
    }
    Column(modifier.clip(CircleShape).then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier).padding(4.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Canvas(Modifier.size(52.dp)) {
            val outer = 5.dp.toPx()
            val inner = 3.dp.toPx()
            val pad = outer / 2
            drawArc(track, 135f, 270f, false, Offset(pad, pad), Size(size.width - outer, size.height - outer), style = Stroke(outer, cap = StrokeCap.Round))
            drawArc(fullColor, 135f, 270f * full.coerceIn(0f, 1f), false, Offset(pad, pad), Size(size.width - outer, size.height - outer), style = Stroke(outer, cap = StrokeCap.Round))
            if (load != null) {
                val gap = outer + 4.dp.toPx()
                val box = size.width - 2 * gap
                drawArc(track, 135f, 270f, false, Offset(gap, gap), Size(box, box), style = Stroke(inner, cap = StrokeCap.Round))
                drawArc(busy, 135f, 270f * load.coerceIn(0f, 1f), false, Offset(gap, gap), Size(box, box), style = Stroke(inner, cap = StrokeCap.Round))
            }
            if (tempColor != null) drawCircle(tempColor, 3.5.dp.toPx(), center)
        }
        Text(label, fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
    }
}

/** "NVIDIA GeForce RTX 4070 SUPER" is "4070 S"; "RTX 3070 Ti" is "3070 Ti". */
internal fun shortGpu(name: String): String {
    val n = name.replace("NVIDIA", "").replace("GeForce", "").replace("RTX", "").replace("AMD", "").replace("Radeon", "").trim()
    return n.replace("SUPER", "S").replace(Regex("\\s+"), " ").trim().ifEmpty { "GPU" }
}

/**
 * The top of every page of the app: back, the page's title, its own actions. The same on each
 * page, with the cockpit's ground and dotted sky behind.
 */
@Composable
internal fun PageTop(title: String, onBack: () -> Unit, menu: Boolean = true, actions: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit = {}) {
    androidx.compose.foundation.layout.Row(
        Modifier.fillMaxWidth().padding(start = 4.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
    ) {
        // The menu, on every page: any page reached from here, the system's Back for the way back.
        // A step of a guided flow (the first start) keeps its arrow.
        if (menu && LocalOpenMenu.current != null) {
            MenuButton()
        } else {
            androidx.compose.material3.IconButton(onClick = onBack) {
                androidx.compose.material3.Icon(androidx.compose.material.icons.Icons.AutoMirrored.Filled.ArrowBack, androidx.compose.ui.res.stringResource(dev.po.remote.R.string.back))
            }
        }
        Text(title, fontSize = 22.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f), maxLines = 1)
        actions()
    }
}

/** The tabs of a page, at the bottom under the thumb (as the Studio's): a label and an icon each. */
@Composable
internal fun BottomTabs(items: List<Pair<String, androidx.compose.ui.graphics.vector.ImageVector>>, selected: Int, onSelect: (Int) -> Unit) {
    NavigationBar(containerColor = MaterialTheme.colorScheme.surfaceContainer) {
        items.forEachIndexed { i, (label, icon) ->
            NavigationBarItem(
                selected = selected == i,
                onClick = { onSelect(i) },
                icon = { androidx.compose.material3.Icon(icon, null) },
                label = { Text(label, fontSize = 11.sp, maxLines = 1) },
            )
        }
    }
}

/** Opens the side menu, from any page (provided by the app's root). */
internal val LocalOpenMenu = androidx.compose.runtime.staticCompositionLocalOf<(() -> Unit)?> { null }

/**
 * What a swipe to the left opens on the page shown (its own panel), set by the page; none,
 * nothing happens. A swipe to the right opens the side menu everywhere.
 */
internal val LocalEdgeAction = androidx.compose.runtime.compositionLocalOf<androidx.compose.runtime.MutableState<(() -> Unit)?>> { androidx.compose.runtime.mutableStateOf(null) }

/** The page's own panel for a swipe to the left, while the page is shown. */
@Composable
internal fun EdgeAction(action: () -> Unit) {
    val slot = LocalEdgeAction.current
    val current = androidx.compose.runtime.rememberUpdatedState(action)
    androidx.compose.runtime.DisposableEffect(slot) {
        val mine: () -> Unit = { current.value() }
        slot.value = mine
        onDispose { if (slot.value === mine) slot.value = null }
    }
}

/**
 * Sideways swipes, from anywhere on the page: to the right opens the side menu, to the left the
 * page's own panel. Looked at after the page (final pass), and taken only when nothing in it used
 * the movement: a slider, a horizontal list, a code block or the gallery's pager keep their own
 * swipes, a vertical scroll stays a scroll, a touch stays a touch. A clear swipe is long enough
 * (56 dp) and mostly sideways.
 */
internal fun Modifier.sideSwipes(enabled: Boolean, toRight: () -> Unit, toLeft: () -> Unit): Modifier =
    this.pointerInput(enabled) {
        if (!enabled) return@pointerInput
        val enough = 56.dp.toPx()
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Final)
            var dx = 0f
            var dy = 0f
            while (true) {
                val event = awaitPointerEvent(PointerEventPass.Final)
                // A second finger: a pinch or a zoom, not a swipe.
                if (event.changes.count { it.pressed } > 1) return@awaitEachGesture
                val change = event.changes.firstOrNull { it.id == down.id } ?: return@awaitEachGesture
                if (!change.pressed) return@awaitEachGesture
                // Something under the finger moved with it (it scrolls, drags, slides): its gesture.
                if (change.isConsumed) return@awaitEachGesture
                val moved = change.positionChange()
                dx += moved.x
                dy += moved.y
                if (kotlin.math.abs(dy) > enough && kotlin.math.abs(dy) > kotlin.math.abs(dx)) return@awaitEachGesture
                if (kotlin.math.abs(dx) > enough && kotlin.math.abs(dx) > kotlin.math.abs(dy) * 2f) {
                    change.consume()
                    if (dx > 0) toRight() else toLeft()
                    // The rest of the swipe is ours.
                    while (true) {
                        val rest = awaitPointerEvent(PointerEventPass.Final)
                        val c = rest.changes.firstOrNull { it.id == down.id } ?: break
                        c.consume()
                        if (!c.pressed) break
                    }
                    return@awaitEachGesture
                }
            }
        }
    }

/**
 * The middle of both edges kept from Android's back gesture (200 dp, the most the system
 * allows), so that a swipe starting there reaches [sideSwipes]. Empty boxes: touches go through.
 */
@Composable
internal fun androidx.compose.foundation.layout.BoxScope.EdgeStrips() {
    Box(Modifier.align(Alignment.CenterStart).width(28.dp).height(200.dp).systemGestureExclusion())
    Box(Modifier.align(Alignment.CenterEnd).width(28.dp).height(200.dp).systemGestureExclusion())
}

/** The ☰ of every page: the side menu, to go anywhere without coming back to the cockpit. */
@Composable
internal fun MenuButton() {
    val open = LocalOpenMenu.current ?: return
    androidx.compose.material3.IconButton(onClick = open) {
        androidx.compose.material3.Icon(androidx.compose.material.icons.Icons.Default.Menu, androidx.compose.ui.res.stringResource(dev.po.remote.R.string.menu))
    }
}

/** A small rounded action, the same everywhere: `on` the chosen or main one. */
@Composable
internal fun ActionPill(text: String, on: Boolean = false, color: Color? = null, onClick: () -> Unit) {
    val tint = color ?: MaterialTheme.colorScheme.primary
    val edge = if (on) tint else MaterialTheme.colorScheme.outlineVariant
    Text(
        text, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1,
        color = if (on) tint else MaterialTheme.colorScheme.onSurface,
        modifier = Modifier.clip(androidx.compose.foundation.shape.RoundedCornerShape(14.dp)).border(1.dp, edge, androidx.compose.foundation.shape.RoundedCornerShape(14.dp))
            .background(if (on) tint.copy(alpha = 0.12f) else MaterialTheme.colorScheme.surface)
            .clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 7.dp),
    )
}


/**
 * A short label, and an (i) that unfolds the full explanation under it: the help stays one touch
 * away without filling the page with sentences.
 */
@Composable
internal fun Hint(short: String, detail: String, modifier: Modifier = Modifier) {
    var open by remember { mutableStateOf(false) }
    Column(modifier) {
        Row(
            Modifier.clip(RoundedCornerShape(8.dp)).clickable { open = !open }.padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(short, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f, fill = false))
            Spacer(Modifier.width(6.dp))
            Icon(Icons.Outlined.Info, contentDescription = null, modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        AnimatedVisibility(open) {
            Text(detail, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
        }
    }
}


/**
 * Whether an action asked for is one that cannot be taken back: a command that deletes, forces or
 * rewrites history. Those are allowed by holding the button, not by a touch that could slip.
 */
internal fun riskyAction(tool: String, summary: String): Boolean {
    val t = tool.lowercase()
    if (t !in setOf("bash", "shell", "powershell", "run", "exec")) return false
    val risky = Regex(
        """(?i)(\brm\s+-|\brm\s+\S|\bdel\s|\brmdir\b|\brd\s|remove-item|\bformat\s|\bmkfs|\bdd\s+if=|git\s+push\s+.*(--force|-f\b)|git\s+reset\s+--hard|git\s+clean\s+-|git\s+branch\s+-D|drop\s+(table|database)|\btruncate\s+table|--force\b|shutdown|\breboot\b)"""
    )
    return risky.containsMatchIn(summary)
}

/**
 * A button allowed by holding it [millis]: it fills as it is held, and acts once full; let go
 * before, nothing happens.
 */
@Composable
internal fun HoldButton(text: String, modifier: Modifier = Modifier, millis: Int = 1000, onDone: () -> Unit) {
    val progress = remember { androidx.compose.animation.core.Animatable(0f) }
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    val haptic = androidx.compose.ui.platform.LocalHapticFeedback.current
    val color = MaterialTheme.colorScheme.error
    androidx.compose.foundation.layout.Box(
        modifier.height(40.dp).clip(RoundedCornerShape(20.dp)).background(color.copy(alpha = 0.18f))
            .pointerInput(Unit) {
                detectTapGestures(onPress = {
                    val filling = scope.launch {
                        progress.snapTo(0f)
                        progress.animateTo(1f, androidx.compose.animation.core.tween(millis, easing = androidx.compose.animation.core.LinearEasing))
                        haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                        onDone()
                    }
                    tryAwaitRelease()
                    if (filling.isActive) {
                        filling.cancel()
                        scope.launch { progress.animateTo(0f) }
                    }
                })
            },
        contentAlignment = Alignment.Center,
    ) {
        androidx.compose.foundation.layout.Box(Modifier.matchParentSize().drawBehind {
            drawRect(color.copy(alpha = 0.55f), size = size.copy(width = size.width * progress.value))
        })
        Text(text, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
    }
}
