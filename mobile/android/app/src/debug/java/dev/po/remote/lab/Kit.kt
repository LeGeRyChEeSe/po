package dev.po.remote.lab

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** A design's colours: every prototype has its own, dark and light. */
data class Palette(
    val bg: Color,
    val surface: Color,
    val surface2: Color,
    val text: Color,
    val dim: Color,
    val faint: Color,
    val accent: Color,
    val onAccent: Color,
    val accent2: Color,
    val ok: Color,
    val warn: Color,
    val err: Color,
    val line: Color,
    val userBubble: Color,
    val onUserBubble: Color,
    val radius: Dp = 18.dp,
)

/** A small subset of markdown, enough for the demo: **bold**, `code`, paragraphs. */
fun md(text: String, p: Palette): AnnotatedString = buildAnnotatedString {
    var i = 0
    while (i < text.length) {
        when {
            text.startsWith("**", i) -> {
                val end = text.indexOf("**", i + 2)
                if (end < 0) { append(text.substring(i)); break }
                withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(text.substring(i + 2, end)) }
                i = end + 2
            }
            text[i] == '`' -> {
                val end = text.indexOf('`', i + 1)
                if (end < 0) { append(text.substring(i)); break }
                withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = p.surface2, color = p.accent2)) { append(text.substring(i + 1, end)) }
                i = end + 1
            }
            else -> { append(text[i]); i++ }
        }
    }
}

/** Three dots breathing one after the other: something is happening. */
@Composable
fun Dots(color: Color, size: Dp = 6.dp) {
    val t = rememberInfiniteTransition(label = "dots")
    Row(horizontalArrangement = Arrangement.spacedBy(size / 2)) {
        repeat(3) { n ->
            val a by t.animateFloat(0.25f, 1f, infiniteRepeatable(tween(520, delayMillis = n * 160), RepeatMode.Reverse), label = "dot$n")
            Box(Modifier.size(size).alpha(a).clip(CircleShape).background(color))
        }
    }
}

/** A pulsing dot: alive. */
@Composable
fun Pulse(color: Color, size: Dp = 8.dp) {
    val t = rememberInfiniteTransition(label = "pulse")
    val a by t.animateFloat(0.35f, 1f, infiniteRepeatable(tween(800), RepeatMode.Reverse), label = "a")
    Box(Modifier.size(size).alpha(a).clip(CircleShape).background(color))
}

fun stateColor(state: SessionState, p: Palette) = when (state) {
    SessionState.Running -> p.accent
    SessionState.Waiting -> p.warn
    SessionState.Done -> p.ok
    SessionState.Failed -> p.err
    SessionState.Idle -> p.faint
}

fun stateLabel(state: SessionState) = when (state) {
    SessionState.Running -> "Po travaille"
    SessionState.Waiting -> "Attend ta réponse"
    SessionState.Done -> "Terminé"
    SessionState.Failed -> "Arrêté sur une erreur"
    SessionState.Idle -> "En pause"
}

/** The conversation: Po's words without a bubble, the user's in one, tools folded to a line. */
@Composable
fun Conversation(demo: DemoState, p: Palette, modifier: Modifier = Modifier, contentPadding: PaddingValues = PaddingValues(16.dp), onTools: (DRow.Tools) -> Unit = {}) {
    val list = rememberLazyListState()
    LaunchedEffect(demo.rows.size) { if (demo.rows.isNotEmpty()) list.animateScrollToItem(demo.rows.lastIndex) }
    LazyColumn(modifier, state = list, contentPadding = contentPadding, verticalArrangement = Arrangement.spacedBy(14.dp)) {
        itemsIndexed(demo.rows) { _, row -> RowView(row, p, onTools) }
    }
}

@Composable
fun RowView(row: DRow, p: Palette, onTools: (DRow.Tools) -> Unit) {
    when (row) {
        is DRow.User -> Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
            Text(
                row.text,
                Modifier.padding(start = 48.dp).clip(RoundedCornerShape(p.radius, p.radius, 6.dp, p.radius)).background(p.userBubble).padding(horizontal = 14.dp, vertical = 10.dp),
                color = p.onUserBubble, fontSize = 16.sp, lineHeight = 22.sp,
            )
        }
        is DRow.Assistant -> Row(verticalAlignment = Alignment.Bottom) {
            Text(md(row.text, p), Modifier.weight(1f, fill = false), color = p.text, fontSize = 16.sp, lineHeight = 24.sp)
            if (row.streaming) {
                Spacer(Modifier.width(6.dp))
                Box(Modifier.padding(bottom = 6.dp)) { Dots(p.accent, 5.dp) }
            }
        }
        is DRow.Thinking -> {
            var open by remember { mutableStateOf(false) }
            Column(Modifier.animateContentSize().clickable { open = !open }) {
                Text("Réfléchi ${row.seconds} s", color = p.dim, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                AnimatedVisibility(open) {
                    Text(row.text, Modifier.padding(top = 6.dp).border(1.dp, p.line, RoundedCornerShape(12.dp)).padding(12.dp), color = p.dim, fontSize = 14.sp, lineHeight = 20.sp)
                }
            }
        }
        is DRow.Tools -> Row(
            Modifier.clip(RoundedCornerShape(10.dp)).clickable { onTools(row) }.padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (row.running) Pulse(p.accent) else Box(Modifier.size(8.dp).clip(CircleShape).background(if (row.tools.all { it.ok }) p.ok.copy(alpha = 0.8f) else p.err))
            Spacer(Modifier.width(10.dp))
            Text(row.summary, color = p.dim, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            Icon(Icons.Default.KeyboardArrowRight, null, Modifier.size(18.dp), tint = p.faint)
        }
        is DRow.Notice -> Text(row.text, color = p.faint, fontSize = 13.sp, modifier = Modifier.fillMaxWidth().padding(vertical = 2.dp))
        is DRow.Image -> Column {
            Box(
                Modifier.fillMaxWidth(0.72f).height(140.dp).clip(RoundedCornerShape(p.radius)).background(Brush.linearGradient(listOf(p.accent.copy(alpha = 0.55f), p.accent2.copy(alpha = 0.35f)))),
                contentAlignment = Alignment.Center,
            ) { Text("📈", fontSize = 34.sp) }
            Text(row.caption, color = p.dim, fontSize = 12.sp, modifier = Modifier.padding(top = 4.dp))
        }
    }
}

/** What a group of tools did, line by line: verb, target, result. */
@Composable
fun ToolsDetail(row: DRow.Tools, p: Palette) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(row.summary, color = p.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
        row.tools.forEach { t ->
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(p.surface2).padding(12.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(t.verb, color = p.accent, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                    Spacer(Modifier.width(8.dp))
                    Text(t.target, color = p.text, fontSize = 14.sp, fontFamily = FontFamily.Monospace, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                if (t.diff.isNotBlank()) {
                    Spacer(Modifier.height(8.dp))
                    t.diff.lines().forEach { l ->
                        val c = when { l.startsWith("+") -> p.ok; l.startsWith("-") -> p.err; else -> p.dim }
                        Text(l, color = c, fontFamily = FontFamily.Monospace, fontSize = 12.sp)
                    }
                }
                if (t.output.isNotBlank()) Text(t.output, color = p.dim, fontFamily = FontFamily.Monospace, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp))
            }
        }
    }
}

/** An action waiting for the user's agreement: what, why, two big buttons. */
@Composable
fun ApprovalCard(a: DApproval, p: Palette, onAnswer: (Boolean) -> Unit, modifier: Modifier = Modifier) {
    Column(
        modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius)).background(p.surface).border(1.5.dp, p.warn.copy(alpha = 0.7f), RoundedCornerShape(p.radius)).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Pulse(p.warn)
            Spacer(Modifier.width(8.dp))
            Text("Po te demande la permission", color = p.warn, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
        }
        Text(a.why, color = p.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
        Text(a.what, color = p.dim, fontSize = 13.sp, fontFamily = FontFamily.Monospace)
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Pill("Refuser", p.surface2, p.text, Modifier.weight(1f), Icons.Default.Close) { onAnswer(false) }
            Pill("Autoriser", p.accent, p.onAccent, Modifier.weight(1f), Icons.Default.Check) { onAnswer(true) }
        }
    }
}

@Composable
fun Pill(label: String, bg: Color, fg: Color, modifier: Modifier = Modifier, icon: ImageVector? = null, onClick: () -> Unit) {
    Row(
        modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp)).background(bg).clickable(onClick = onClick).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(icon, null, Modifier.size(18.dp), tint = fg)
            Spacer(Modifier.width(6.dp))
        }
        Text(label, color = fg, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
    }
}

/** The input: attach, text, send (or stop while Po works). Queued messages show above it. */
@Composable
fun Composer(demo: DemoState, p: Palette, modifier: Modifier = Modifier, placeholder: String = "Écris à Po…", onPlus: () -> Unit = {}) {
    Column(modifier) {
        demo.queue.forEachIndexed { i, q ->
            Row(
                Modifier.fillMaxWidth().padding(bottom = 6.dp).clip(RoundedCornerShape(14.dp)).background(p.surface2).padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("En attente", color = p.accent2, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                Spacer(Modifier.width(8.dp))
                Text(q, color = p.dim, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Icon(Icons.Default.Close, "Retirer", Modifier.size(18.dp).clickable { demo.queue.removeAt(i) }, tint = p.faint)
            }
        }
        Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(p.surface).border(1.dp, p.line, RoundedCornerShape(28.dp)).padding(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.size(44.dp).clip(CircleShape).background(p.surface2).clickable(onClick = onPlus), contentAlignment = Alignment.Center) {
                Icon(Icons.Default.Add, "Ajouter", tint = p.text)
            }
            Box(Modifier.weight(1f).padding(horizontal = 12.dp), contentAlignment = Alignment.CenterStart) {
                if (demo.draft.isEmpty()) Text(if (demo.running) "Ajouter à la suite…" else placeholder, color = p.faint, fontSize = 16.sp)
                BasicTextField(
                    demo.draft, { demo.draft = it },
                    textStyle = TextStyle(color = p.text, fontSize = 16.sp),
                    cursorBrush = SolidColor(p.accent),
                    maxLines = 5,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            val canSend = demo.draft.isNotBlank()
            Box(
                Modifier.size(44.dp).clip(CircleShape).background(if (canSend || demo.running) p.accent else p.surface2)
                    .clickable { if (canSend) demo.send(demo.draft) else if (demo.running) demo.stop() },
                contentAlignment = Alignment.Center,
            ) {
                if (!canSend && demo.running) Box(Modifier.size(14.dp).clip(RoundedCornerShape(3.dp)).background(p.onAccent))
                else Text("↑", color = if (canSend) p.onAccent else p.faint, fontSize = 20.sp, fontWeight = FontWeight.Bold)
            }
        }
    }
}

/** The line above the input while Po works: breathing dots, what it does, the time. */
@Composable
fun WorkLine(demo: DemoState, p: Palette, onAgents: () -> Unit = {}) {
    if (!demo.running) return
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Dots(p.accent)
        Spacer(Modifier.width(10.dp))
        Text("Po travaille · 2 min 14 s", color = p.dim, fontSize = 14.sp)
        val n = demo.agents.count { it.running }
        if (n > 0) {
            Text(" · ", color = p.faint, fontSize = 14.sp)
            Text("$n assistant${if (n > 1) "s" else ""} en cours", color = p.accent2, fontSize = 14.sp, fontWeight = FontWeight.Medium, modifier = Modifier.clickable(onClick = onAgents))
        }
    }
}

fun ideaLabel(s: IdeaStatus) = when (s) {
    IdeaStatus.Working -> "En cours"
    IdeaStatus.Queued -> "À faire"
    IdeaStatus.Held -> "En attente"
    IdeaStatus.Trial -> "À essayer"
    IdeaStatus.Later -> "À tester plus tard"
    IdeaStatus.Kept -> "Gardée"
    IdeaStatus.Undone -> "Annulée"
}

fun ideaColor(s: IdeaStatus, p: Palette) = when (s) {
    IdeaStatus.Working -> p.accent
    IdeaStatus.Queued -> p.dim
    IdeaStatus.Held -> p.faint
    IdeaStatus.Trial -> p.warn
    IdeaStatus.Later -> p.accent2
    IdeaStatus.Kept -> p.ok
    IdeaStatus.Undone -> p.err
}

/** A switch in the design's colours, not Material's default purple. */
@Composable
fun themedSwitch(p: Palette) = androidx.compose.material3.SwitchDefaults.colors(
    checkedThumbColor = p.onAccent, checkedTrackColor = p.accent,
    uncheckedThumbColor = p.dim, uncheckedTrackColor = p.surface2, uncheckedBorderColor = p.line,
)
