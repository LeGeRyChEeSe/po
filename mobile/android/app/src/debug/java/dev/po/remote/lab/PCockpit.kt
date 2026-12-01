package dev.po.remote.lab

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.CutCornerShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val TABS = listOf("Cockpit", "Sessions", "Labs", "Équipe", "PC")

/**
 * Concept C, "Cockpit": home is a live overview of everything on the PC, read from the bottom up
 * (the most urgent card sits under the thumb), each card answerable where it is. A floating tab
 * bar you can slide along; swiped up, it opens all of Po.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CockpitDesign(demo: DemoState, dark: Boolean) {
    val p = nightFlight(dark)
    val haptic = LocalHapticFeedback.current
    var tab by remember { mutableIntStateOf(0) }
    var inSession by remember { mutableStateOf(false) }
    var everything by remember { mutableStateOf(false) }
    var switches by remember { mutableStateOf(false) }
    var tools by remember { mutableStateOf<DRow.Tools?>(null) }
    var idea by remember { mutableStateOf<DIdea?>(null) }
    var live by remember { mutableStateOf<DIdea?>(null) }

    BackHandler(enabled = inSession || live != null || tab != 0 || switches) {
        when {
            live != null -> live = null
            inSession -> inSession = false
            switches -> switches = false
            else -> tab = 0
        }
    }

    Box(Modifier.fillMaxSize().background(p.bg)) {
        DotGrid(p)
        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
            if (inSession) {
                SessionScreen(demo, p, onBack = { inSession = false }) { tools = it }
            } else {
                Row(
                    Modifier.fillMaxWidth().pointerInput(Unit) { detectVerticalDragGestures { _, dy -> if (dy > 14) switches = true; if (dy < -14) switches = false } }
                        .padding(horizontal = 20.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(TABS[tab], color = p.text, fontSize = 26.sp, fontWeight = FontWeight.Medium)
                        if (tab == 0) Text("${if (demo.approval != null) "1 chose t'attend" else "Rien ne t'attend"} · 3 en vol", color = p.dim, fontSize = 13.sp)
                    }
                    Text("🐼", fontSize = 28.sp)
                }
                AnimatedVisibility(switches, enter = expandVertically(), exit = shrinkVertically()) { QuickSwitches(demo, p) }
                Box(Modifier.weight(1f)) {
                    when (tab) {
                        0 -> CockpitHome(demo, p, onSession = { inSession = true }, onLabs = { tab = 2 })
                        1 -> LazyColumn(contentPadding = PaddingValues(12.dp)) { items(demo.sessions) { SessionRow(it, p) { inSession = true } } }
                        2 -> LabsSpace(demo, p, Modifier.fillMaxSize(), PaddingValues(horizontal = 16.dp, vertical = 8.dp)) { idea = it }
                        3 -> AgentsList(demo, p)
                        else -> LazyColumn(contentPadding = PaddingValues(16.dp)) { item { PcPanel(demo, p) } }
                    }
                }
                TabBar(tab, demo, p, onTab = { haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove); tab = it }, onUp = { everything = true })
            }
        }
        if (live != null) Box(Modifier.statusBarsPadding()) { LabsLive(demo, live!!, p) { live = null } }
    }

    if (everything) {
        ModalBottomSheet(onDismissRequest = { everything = false }, containerColor = p.surface) {
            Column(Modifier.padding(horizontal = 16.dp)) {
                Text("Tout Po", color = p.text, fontSize = 22.sp, fontWeight = FontWeight.Medium)
                Text("Chaque fonction en mots simples · tape « / » pour les commandes", color = p.dim, fontSize = 13.sp)
                Box(Modifier.height(520.dp)) { SettingsList(p, contentPadding = PaddingValues(0.dp)) }
            }
        }
    }
    tools?.let { t -> ModalBottomSheet(onDismissRequest = { tools = null }, containerColor = p.surface) { Box(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) { ToolsDetail(t, p) } } }
    idea?.let { i -> ModalBottomSheet(onDismissRequest = { idea = null }, containerColor = p.surface) { IdeaCard(demo, i, p, onLive = { idea = null; live = i }, onClose = { idea = null }) } }
}

@Composable
private fun DotGrid(p: Palette) {
    Canvas(Modifier.fillMaxSize()) {
        val step = 22.dp.toPx()
        var y = step / 2
        while (y < size.height) {
            var x = step / 2
            while (x < size.width) { drawCircle(p.line.copy(alpha = 0.5f), 1.2.dp.toPx(), Offset(x, y)); x += step }
            y += step
        }
    }
}

/** Reverse gravity: calm things at the top, what needs the user at the bottom, under the thumb. */
@Composable
private fun CockpitHome(demo: DemoState, p: Palette, onSession: () -> Unit, onLabs: () -> Unit) {
    Column(Modifier.fillMaxSize().padding(horizontal = 14.dp), verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.Bottom)) {
        Card(p, p.ok) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("PC-BUREAU", color = p.text, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                Text("RAM 52/64 · 4070S 93 % · 71°", color = p.dim, fontSize = 12.sp)
            }
        }
        Card(p, p.accent2, onClick = onLabs) {
            Text("PO LABS · #12", color = p.accent2, fontSize = 12.sp, fontWeight = FontWeight.Bold)
            Text("Course sur la langue dans les tests", color = p.text, fontSize = 15.sp)
            StageTrack(listOf("Lire", "Changer", "Compiler", "À essayer"), 2, p)
        }
        Card(p, p.accent, onClick = onSession) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("EN VOL", color = p.accent, fontSize = 12.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                Text("86 jetons/s", color = p.faint, fontSize = 12.sp)
            }
            Text(demo.sessions[0].title, color = p.text, fontSize = 15.sp)
            Sparkline(p.accent)
        }
        demo.approval?.let { a ->
            Card(p, p.warn) {
                Text("T'ATTEND · Refonte de l'app mobile", color = p.warn, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                Text(a.why, color = p.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                Text(a.what, color = p.dim, fontSize = 13.sp)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 6.dp)) {
                    Pill("Refuser", p.surface2, p.text, Modifier.weight(1f)) { demo.approve(false) }
                    HoldButton("Maintenir pour autoriser", p, Modifier.weight(1.4f)) { demo.approve(true) }
                }
            }
        }
        Spacer(Modifier.height(4.dp))
    }
}

@Composable
private fun Card(p: Palette, edge: Color, onClick: (() -> Unit)? = null, content: @Composable () -> Unit) {
    val shape = CutCornerShape(topEnd = 14.dp)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(p.surface).border(1.dp, edge.copy(alpha = 0.45f), shape)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier).padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) { content() }
}

@Composable
private fun StageTrack(stages: List<String>, at: Int, p: Palette) {
    Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        stages.forEachIndexed { i, s ->
            Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally) {
                Box(Modifier.fillMaxWidth().height(4.dp).clip(RoundedCornerShape(2.dp)).background(if (i <= at) p.accent2 else p.surface2))
                Text(s, color = if (i == at) p.accent2 else p.faint, fontSize = 11.sp)
            }
            if (i < stages.lastIndex) Spacer(Modifier.width(4.dp))
        }
    }
}

@Composable
private fun Sparkline(color: Color) {
    val points = remember { listOf(0.4f, 0.55f, 0.5f, 0.8f, 0.7f, 0.9f, 0.6f, 0.75f, 0.85f, 0.65f, 0.9f, 0.8f) }
    Canvas(Modifier.fillMaxWidth().height(28.dp)) {
        val path = Path()
        points.forEachIndexed { i, v ->
            val x = size.width * i / (points.size - 1)
            val y = size.height * (1 - v)
            if (i == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        drawPath(path, color, style = Stroke(2.dp.toPx()))
    }
}

/** A risky approval asks a press held for a moment: no accidental "yes" in the pocket. */
@Composable
private fun HoldButton(label: String, p: Palette, modifier: Modifier, onDone: () -> Unit) {
    var progress by remember { mutableStateOf(0f) }
    val haptic = LocalHapticFeedback.current
    Box(
        modifier.height(48.dp).clip(RoundedCornerShape(24.dp)).background(p.surface2).pointerInput(Unit) {
            detectTapGestures(onPress = {
                val start = System.currentTimeMillis()
                val released = coroutineScope {
                    val ticker = launch {
                        while (true) {
                            progress = ((System.currentTimeMillis() - start) / 700f).coerceAtMost(1f)
                            delay(16)
                        }
                    }
                    val up = tryAwaitRelease()
                    ticker.cancel()
                    up
                }
                if (released && progress >= 1f) { haptic.performHapticFeedback(HapticFeedbackType.LongPress); onDone() }
                progress = 0f
            })
        },
        contentAlignment = Alignment.CenterStart,
    ) {
        Box(Modifier.fillMaxWidth(progress.coerceIn(0f, 1f)).height(48.dp).background(p.accent))
        Text(label, color = if (progress > 0.5f) p.onAccent else p.text, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.fillMaxWidth(), textAlign = androidx.compose.ui.text.style.TextAlign.Center)
    }
}

@Composable
private fun QuickSwitches(demo: DemoState, p: Palette) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        listOf("⏸ Tout en pause" to p.warn, "🌙 Ne pas déranger" to p.accent2, "🧪 Labs" to p.accent2, "⚡ Libérer la RAM" to p.ok).forEach { (l, c) ->
            Text(l, color = c, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1,
                modifier = Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).background(c.copy(alpha = 0.13f)).clickable { if (l.contains("pause")) demo.labsRunning = false }.padding(vertical = 10.dp, horizontal = 6.dp),
                textAlign = androidx.compose.ui.text.style.TextAlign.Center)
        }
    }
}

/** The floating tab bar: tap or slide along it; swipe it up for all of Po. Each icon carries a live state. */
@Composable
private fun TabBar(tab: Int, demo: DemoState, p: Palette, onTab: (Int) -> Unit, onUp: () -> Unit) {
    val glyphs = listOf("◎", "≡", "⚗", "☷", "▣")
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp).clip(RoundedCornerShape(22.dp)).background(p.surface).border(1.dp, p.line, RoundedCornerShape(22.dp))
            .pointerInput(Unit) {
                var last = -1
                detectDragGestures { change, d ->
                    if (d.y < -16 && kotlin.math.abs(d.y) > kotlin.math.abs(d.x)) { onUp(); return@detectDragGestures }
                    val i = (change.position.x / size.width * TABS.size).toInt().coerceIn(0, TABS.lastIndex)
                    if (i != last) { last = i; onTab(i) }
                }
            }.padding(6.dp),
    ) {
        TABS.forEachIndexed { i, label ->
            val on = i == tab
            Column(Modifier.weight(1f).clip(RoundedCornerShape(16.dp)).background(if (on) p.text else Color.Transparent).clickable { onTab(i) }.padding(vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Box {
                    Text(glyphs[i], color = if (on) p.bg else p.dim, fontSize = 18.sp)
                    val badge = when (i) { 0 -> if (demo.approval != null) p.warn else null; 2 -> if (demo.labsRunning) p.accent2 else null; 3 -> if (demo.agents.any { it.running }) sky(true) else null; else -> null }
                    if (badge != null) Box(Modifier.align(Alignment.TopEnd).padding(start = 16.dp).size(7.dp).clip(CircleShape).background(badge))
                }
                Text(label, color = if (on) p.bg else p.dim, fontSize = 11.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun SessionScreen(demo: DemoState, p: Palette, onBack: () -> Unit, onTools: (DRow.Tools) -> Unit) {
    Column(Modifier.fillMaxSize().imePadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onBack), contentAlignment = Alignment.Center) { Text("‹", color = p.text, fontSize = 26.sp) }
            Column(Modifier.weight(1f)) {
                Text(demo.sessions[0].title, color = p.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text("studio-video · en vol", color = p.accent, fontSize = 12.sp)
            }
        }
        Conversation(demo, p, Modifier.weight(1f), PaddingValues(horizontal = 18.dp, vertical = 10.dp), onTools)
        Column(Modifier.padding(horizontal = 12.dp)) {
            demo.approval?.let { ApprovalCard(it, p, demo::approve, Modifier.padding(bottom = 8.dp)) }
            WorkLine(demo, p)
            Composer(demo, p, Modifier.padding(bottom = 6.dp))
        }
    }
}
