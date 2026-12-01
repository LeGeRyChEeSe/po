package dev.po.remote.lab

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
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
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

fun atelier(dark: Boolean) = if (dark) Palette(
    bg = Color(0xFF0F1214), surface = Color(0xFF161A1D), surface2 = Color(0xFF1D2226), text = Color(0xFFECEFEC), dim = Color(0xFFA5AEAA),
    faint = Color(0xFF7C8580), accent = Color(0xFF6FD39B), onAccent = Color(0xFF062616), accent2 = Color(0xFFB7A5FF), ok = Color(0xFF6FD39B),
    warn = Color(0xFFFFB84D), err = Color(0xFFF27D70), line = Color(0xFF2E353B), userBubble = Color(0xFF1F2A26), onUserBubble = Color(0xFFECEFEC),
) else Palette(
    bg = Color(0xFFF6F4EE), surface = Color(0xFFFFFFFF), surface2 = Color(0xFFEEEBE3), text = Color(0xFF171A1C), dim = Color(0xFF555D5A),
    faint = Color(0xFF6A716D), accent = Color(0xFF17784A), onAccent = Color(0xFFFFFFFF), accent2 = Color(0xFF5B45C8), ok = Color(0xFF17784A),
    warn = Color(0xFF8F5A00), err = Color(0xFFB3382B), line = Color(0xFFD6D1C5), userBubble = Color(0xFFE3EDE6), onUserBubble = Color(0xFF171A1C),
)

private fun skyOf(dark: Boolean) = if (dark) Color(0xFF6EC1F5) else Color(0xFF1A65B0)
private val ROOMS = listOf("Maintenant", "Sessions", "Labo", "Équipe", "PC")
private val GLYPHS = listOf("⌂", "▤", "⚗", "⚇", "▣")

/**
 * P1 "Atelier", the combination: home is the situation (what needs me, what moves, is the PC
 * well), each Po system a room in a floating bar; the conversation is full screen but never a
 * dead end - switch session, controls and everything else stay in the bottom strip. Three
 * gestures, each with a visible twin: scrub the bar, pull up (controls, then all of Po), swipe the
 * Pulse (which conversation).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AtelierDesign(demo: DemoState, dark: Boolean) {
    val p = atelier(dark)
    val sky = skyOf(dark)
    val haptic = LocalHapticFeedback.current
    var room by remember { mutableIntStateOf(0) }
    var conversation by remember { mutableStateOf(false) }
    var deck by remember { mutableIntStateOf(0) }
    var activity by remember { mutableStateOf(false) }
    var memory by remember { mutableStateOf(false) }
    var tools by remember { mutableStateOf<DRow.Tools?>(null) }
    var idea by remember { mutableStateOf<DIdea?>(null) }
    var live by remember { mutableStateOf<DIdea?>(null) }
    var testZone by remember { mutableStateOf<DIdea?>(null) }

    BackHandler(enabled = conversation || live != null || testZone != null || room != 0) {
        when {
            testZone != null -> testZone = null
            live != null -> live = null
            conversation -> conversation = false
            else -> room = 0
        }
    }

    Box(Modifier.fillMaxSize().background(p.bg)) {
        if (conversation) {
            ConversationRoom(demo, p, sky, onBack = { conversation = false }, onDeck = { deck = it }, onActivity = { activity = true }, onMemory = { memory = true }) { tools = it }
        } else {
            Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
                Box(Modifier.weight(1f)) {
                    when (room) {
                        0 -> NowRoom(demo, p, sky, onConversation = { conversation = true }, onLabs = { room = 2 }, onPc = { room = 4 }, onSettings = { deck = 2 })
                        1 -> Column {
                            RoomTitle("Sessions", p)
                            LazyColumn(contentPadding = PaddingValues(horizontal = 12.dp)) { items(demo.sessions) { SessionRow(it, p) { conversation = true } } }
                        }
                        2 -> Column {
                            RoomTitle("Labo", p)
                            LabsSpace(demo, p, Modifier.fillMaxSize(), PaddingValues(horizontal = 16.dp, vertical = 4.dp)) { idea = it }
                        }
                        3 -> Column {
                            RoomTitle("Équipe", p)
                            AgentsList(demo, p)
                        }
                        else -> Column {
                            RoomTitle("PC", p)
                            LazyColumn(contentPadding = PaddingValues(16.dp)) { item { PcPanel(demo, p) } }
                        }
                    }
                }
                Bar(room, demo, p, sky, onRoom = { haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove); room = it }, onPullUp = { deck = it })
            }
        }
        if (live != null) Box(Modifier.statusBarsPadding()) { LabsLive(demo, live!!, p) { live = null } }
        AnimatedVisibility(testZone != null, enter = slideInVertically { it }, exit = slideOutVertically { it }) {
            testZone?.let { TestZone(demo, it, p) { testZone = null } }
        }
    }

    if (deck > 0) {
        val state = rememberModalBottomSheetState(skipPartiallyExpanded = deck == 2)
        ModalBottomSheet(onDismissRequest = { deck = 0 }, sheetState = state, containerColor = p.surface, scrimColor = Color.Black.copy(alpha = 0.56f)) {
            if (deck == 1) Controls(p) { deck = 2 } else AllOfPo(p)
        }
    }
    if (activity) {
        ModalBottomSheet(onDismissRequest = { activity = false }, containerColor = p.surface) {
            Column(Modifier.height(560.dp)) {
                Text("En ce moment, à côté", color = p.text, fontSize = 20.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 20.dp))
                AgentsList(demo, p, Modifier.weight(1f))
            }
        }
    }
    if (memory) {
        ModalBottomSheet(onDismissRequest = { memory = false }, containerColor = p.surface) {
            Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Mémoire de travail", color = p.text, fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
                Meter("Ce que Po a en tête pour cette conversation", 0.68f, "68 %", p)
                Text("Quand elle sera pleine, Po résumera le début tout seul. Tu peux aussi le faire maintenant.", color = p.dim, fontSize = 14.sp)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Pill("Résumer maintenant", p.surface2, p.text, Modifier.weight(1f)) { memory = false }
                    Pill("Nouvelle conversation", p.surface2, p.text, Modifier.weight(1f)) { memory = false }
                }
            }
        }
    }
    tools?.let { t -> ModalBottomSheet(onDismissRequest = { tools = null }, containerColor = p.surface) { Box(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) { ToolsDetail(t, p) } } }
    idea?.let { i ->
        ModalBottomSheet(onDismissRequest = { idea = null }, containerColor = p.surface) {
            IdeaCard(demo, i, p, onLive = {
                idea = null
                if (i.status == IdeaStatus.Later || i.status == IdeaStatus.Trial) testZone = i else live = i
            }, onClose = { idea = null })
        }
    }
}

@Composable
private fun RoomTitle(title: String, p: Palette) {
    Text(title, color = p.text, fontSize = 26.sp, fontWeight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp))
}

/** Maintenant: the situation first, top-anchored; what needs the user pinned above the launch pad. */
@Composable
private fun NowRoom(demo: DemoState, p: Palette, sky: Color, onConversation: () -> Unit, onLabs: () -> Unit, onPc: () -> Unit, onSettings: () -> Unit) {
    Box(Modifier.fillMaxSize()) {
        Canvas(Modifier.fillMaxSize()) {
            val step = 22.dp.toPx()
            var y = step
            while (y < size.height) { var x = step / 2; while (x < size.width) { drawCircle(p.line.copy(alpha = 0.6f), 1.2.dp.toPx(), Offset(x, y)); x += step }; y += step }
        }
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("(•ᴥ•) Bonsoir", color = p.text, fontSize = 26.sp, fontWeight = FontWeight.Bold)
                    Text("2 en cours · ${if (demo.approval != null) "1 attend ton accord · " else ""}Labo #12", color = p.dim, fontSize = 14.sp)
                }
                Box(Modifier.size(44.dp).clip(CircleShape).background(p.surface2).clickable(onClick = onSettings), contentAlignment = Alignment.Center) { Text("K", color = p.text, fontWeight = FontWeight.Bold) }
            }
            LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                item {
                    LivingCard(if (demo.approval != null) "◉ ATTEND TON ACCORD · 2:13" else "◉ PO TRAVAILLE · 2:13", if (demo.approval != null) p.warn else p.accent, "Po", p, onConversation) {
                        Text("Interruptions prématurées de Po", color = p.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                        PulseLine(if (demo.approval != null) p.warn else p.accent, demo.running)
                        Text("Objectifs 2/3 · 2 aides · ${demo.queue.size} en file  ›", color = p.dim, fontSize = 13.sp)
                    }
                }
                item {
                    LivingCard("○ AU REPOS · 1 h", p.faint, "Strata", p, onConversation) {
                        Text("Vidéo Wan 2.2 en 480p", color = p.text, fontSize = 16.sp)
                        Text("« La vidéo est prête : 5 s, 480p, 98 s de calcul. »  ›", color = p.dim, fontSize = 13.sp)
                    }
                }
                item {
                    LivingCard("⚗ LABO · ${if (demo.labsRunning) "travaille sur #12" else "en pause"}", p.accent2, "6 min", p, onLabs) {
                        Text("Course sur la langue dans les tests", color = p.text, fontSize = 16.sp)
                        Stages(p)
                        Text("#2 mis de côté · 2 idées en file  ›", color = p.dim, fontSize = 13.sp)
                    }
                }
                item {
                    LivingCard("▣ PC-BUREAU · en ligne", p.ok, "", p, onPc) {
                        Text("Qwen Flash prêt · carte 93 % · 71 °C", color = p.text, fontSize = 15.sp)
                        Meter("Mémoire vidéo", 11.2f / 12f, "11,2 / 12 Go", p)
                    }
                }
                item { Text("RÉCENTES   Notes chiffrées · Boutique · Plan de la v0.2", color = p.faint, fontSize = 12.sp, modifier = Modifier.padding(start = 6.dp, top = 4.dp)) }
            }
            // The tray: what needs the user, under the thumb, inert for 600 ms when it arrives.
            demo.approval?.let { a ->
                var armed by remember(a) { mutableStateOf(false) }
                LaunchedEffect(a) { delay(600); armed = true }
                Column(
                    Modifier.padding(horizontal = 12.dp).fillMaxWidth().clip(CutCornerShape(topStart = 12.dp)).background(p.surface).border(1.5.dp, p.warn.copy(alpha = 0.7f), CutCornerShape(topStart = 12.dp)).padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text("PO DEMANDE TON ACCORD · Refonte de l'app", color = p.warn, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                    Text(a.why, color = p.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                    Text("« Je la réinitialise pour libérer la mémoire bloquée. »", color = p.dim, fontSize = 13.sp)
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Pill("Refuser", p.surface2, p.text, Modifier.weight(1f)) { if (armed) demo.approve(false) }
                        Pill("Autoriser", if (armed) p.accent else p.surface2, if (armed) p.onAccent else p.faint, Modifier.weight(1f)) { if (armed) demo.approve(true) }
                    }
                }
            }
            LaunchPad(demo, p, onConversation)
        }
    }
}

@Composable
private fun LivingCard(state: String, color: Color, right: String, p: Palette, onClick: () -> Unit, content: @Composable () -> Unit) {
    val shape = RoundedCornerShape(p.radius)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(p.surface).border(1.dp, p.line, shape).clickable(onClick = onClick).padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(state, color = color, fontSize = 12.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
            Text(right, color = p.faint, fontSize = 12.sp)
        }
        content()
    }
}

/** A line drawn from the real speed of the model: alive while Po writes, frozen with a dot when it waits. */
@Composable
private fun PulseLine(color: Color, moving: Boolean) {
    var phase by remember { mutableIntStateOf(0) }
    LaunchedEffect(moving) { while (moving) { delay(180); phase++ } }
    val values = remember { List(40) { 0.35f + 0.5f * kotlin.math.abs(kotlin.math.sin(it * 0.9 + it % 3)).toFloat() } }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Canvas(Modifier.weight(1f).height(26.dp)) {
            val path = Path()
            val n = 28
            for (i in 0 until n) {
                val v = values[(i + phase) % values.size]
                val x = size.width * i / (n - 1)
                val y = size.height * (1 - v)
                if (i == 0) path.moveTo(x, y) else path.lineTo(x, y)
            }
            drawPath(path, color, style = Stroke(2.dp.toPx()))
            drawCircle(color, 3.dp.toPx(), Offset(size.width, size.height * (1 - values[(n - 1 + phase) % values.size])))
        }
        Text("  84/s", color = color, fontSize = 12.sp)
    }
}

@Composable
private fun Stages(p: Palette) {
    val stages = listOf("Lire", "Changer", "Compiler", "Vérifier", "À essayer")
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        stages.forEachIndexed { i, s ->
            Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally) {
                Box(Modifier.size(if (i == 2) 12.dp else 9.dp).clip(CircleShape).background(if (i <= 2) p.accent2 else p.surface2))
                Text(s, color = if (i == 2) p.accent2 else p.faint, fontSize = 10.sp)
            }
        }
    }
}

/** The launch pad: ask Po anything from home, in the project chosen. */
@Composable
private fun LaunchPad(demo: DemoState, p: Palette, onSend: () -> Unit) {
    var text by remember { mutableStateOf("") }
    Row(
        Modifier.padding(12.dp).fillMaxWidth().clip(RoundedCornerShape(26.dp)).background(p.surface).border(1.dp, p.line, RoundedCornerShape(26.dp)).padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.weight(1f)) {
            if (text.isEmpty()) Text("✦ Demander quelque chose à Po…", color = p.faint, fontSize = 16.sp)
            BasicTextField(text, { text = it }, textStyle = TextStyle(color = p.text, fontSize = 16.sp), cursorBrush = SolidColor(p.accent), singleLine = true, modifier = Modifier.fillMaxWidth())
        }
        Text("Po ▾", color = p.dim, fontSize = 14.sp, modifier = Modifier.padding(horizontal = 8.dp))
        Box(Modifier.size(36.dp).clip(CircleShape).background(if (text.isBlank()) p.surface2 else p.accent).clickable {
            if (text.isNotBlank()) { demo.running = false; demo.send(text); text = ""; onSend() }
        }, contentAlignment = Alignment.Center) { Text(if (text.isBlank()) "🎙" else "↑", color = if (text.isBlank()) p.text else p.onAccent) }
    }
}

/** The floating bar: tap or scrub through the rooms; its grip pulled up opens the Deck. */
@Composable
private fun Bar(room: Int, demo: DemoState, p: Palette, sky: Color, onRoom: (Int) -> Unit, onPullUp: (Int) -> Unit) {
    Column(Modifier.padding(horizontal = 12.dp).padding(bottom = 8.dp).fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(p.surface2)
        .pointerInput(Unit) {
            var last = -1
            var up = 0f
            detectDragGestures(onDragStart = { up = 0f }, onDragEnd = { if (up < -120) onPullUp(2) else if (up < -30) onPullUp(1) }) { change, d ->
                up += d.y
                if (kotlin.math.abs(d.y) > kotlin.math.abs(d.x)) return@detectDragGestures
                val i = (change.position.x / size.width * ROOMS.size).toInt().coerceIn(0, ROOMS.lastIndex)
                if (i != last) { last = i; onRoom(i) }
            }
        }) {
        Box(Modifier.fillMaxWidth().padding(top = 6.dp), contentAlignment = Alignment.Center) { Box(Modifier.size(width = 36.dp, height = 4.dp).clip(RoundedCornerShape(2.dp)).background(p.line)) }
        Row(Modifier.fillMaxWidth().padding(6.dp)) {
            ROOMS.forEachIndexed { i, label ->
                val on = i == room
                Column(Modifier.weight(1f).clip(RoundedCornerShape(16.dp)).background(if (on) p.accent.copy(alpha = 0.18f) else Color.Transparent).clickable { onRoom(i) }.padding(vertical = 7.dp),
                    horizontalAlignment = Alignment.CenterHorizontally) {
                    Box {
                        if (i == 2 && demo.labsRunning) CircularProgressIndicator(progress = { 0.55f }, modifier = Modifier.size(26.dp), color = p.accent2, trackColor = Color.Transparent, strokeWidth = 2.dp)
                        Text(GLYPHS[i], color = if (on) p.accent else p.dim, fontSize = 18.sp, modifier = Modifier.align(Alignment.Center))
                        val count = when (i) { 0 -> if (demo.approval != null) "1" else null; 3 -> demo.agents.count { it.running }.takeIf { it > 0 }?.toString(); else -> null }
                        if (count != null) Text(count, color = Color.Black, fontSize = 9.sp, fontWeight = FontWeight.Bold,
                            modifier = Modifier.align(Alignment.TopEnd).clip(CircleShape).background(if (i == 0) p.warn else sky).padding(horizontal = 4.dp))
                    }
                    Text(label, color = if (on) p.text else p.dim, fontSize = 11.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1)
                }
            }
        }
    }
}

/** The conversation, full screen; at the bottom: the decision dock, the Pulse (swipe: other live conversation), the input. */
@Composable
private fun ConversationRoom(demo: DemoState, p: Palette, sky: Color, onBack: () -> Unit, onDeck: (Int) -> Unit, onActivity: () -> Unit, onMemory: () -> Unit, onTools: (DRow.Tools) -> Unit) {
    val live = demo.sessions.filter { it.state == SessionState.Running || it.state == SessionState.Waiting }
    var shown by remember { mutableIntStateOf(0) }
    Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().imePadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onBack), contentAlignment = Alignment.Center) { Text("‹", color = p.text, fontSize = 26.sp) }
            Column(Modifier.weight(1f)) {
                Text(live.getOrNull(shown)?.title ?: "", color = p.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(live.getOrNull(shown)?.project ?: "", color = p.faint, fontSize = 12.sp)
            }
            Box(Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onMemory), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(progress = { 0.68f }, modifier = Modifier.size(24.dp), color = p.accent, trackColor = p.surface2, strokeWidth = 3.dp)
            }
        }
        Conversation(demo, p, Modifier.weight(1f), PaddingValues(horizontal = 20.dp, vertical = 12.dp), onTools)
        Column(Modifier.padding(horizontal = 12.dp)) {
            demo.approval?.let { ApprovalCard(it, p, demo::approve, Modifier.padding(bottom = 8.dp)) }
            // The Pulse: what Po does; swipe it for the other live conversation, pull it up for the controls.
            var total by remember { mutableStateOf(Offset.Zero) }
            Row(
                Modifier.fillMaxWidth().height(42.dp).clip(RoundedCornerShape(14.dp)).pointerInput(live.size) {
                    detectDragGestures(onDragStart = { total = Offset.Zero }, onDragEnd = {
                        when {
                            total.y < -40 && kotlin.math.abs(total.y) > kotlin.math.abs(total.x) -> onDeck(1)
                            total.x < -60 -> shown = (shown + 1) % live.size.coerceAtLeast(1)
                            total.x > 60 -> shown = (shown - 1 + live.size) % live.size.coerceAtLeast(1)
                        }
                    }) { c, d -> c.consume(); total += d }
                }.padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (demo.running) Dots(p.accent) else Box(Modifier.size(8.dp).clip(CircleShape).background(p.ok))
                Spacer(Modifier.width(10.dp))
                Text(if (demo.running) "Teste en vrai · 2:13 · 84/s" else "Po t'écoute", color = p.dim, fontSize = 14.sp, modifier = Modifier.weight(1f))
                Text("2 aides · 1 tâche ›", color = sky, fontSize = 13.sp, fontWeight = FontWeight.Medium, modifier = Modifier.clickable(onClick = onActivity))
                Spacer(Modifier.width(8.dp))
                Row { live.indices.forEach { i -> Box(Modifier.padding(1.5.dp).size(5.dp).clip(CircleShape).background(if (i == shown) p.text else p.line)) } }
            }
            Composer(demo, p, Modifier.padding(bottom = 6.dp), onPlus = { onDeck(1) })
        }
    }
}

/** Deck, first step: the controls of the conversation, at keyboard height. */
@Composable
private fun Controls(p: Palette, onAll: () -> Unit) {
    var way by remember { mutableIntStateOf(1) }
    var ask by remember { mutableStateOf(true) }
    var think by remember { mutableIntStateOf(1) }
    Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            listOf("📷" to "Photo", "🖼" to "Galerie", "📄" to "Fichier", "🎙" to "Dicter").forEach { (g, l) ->
                Column(Modifier.weight(1f).clip(RoundedCornerShape(18.dp)).background(p.surface2).clickable {}.padding(vertical = 12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(g, fontSize = 20.sp); Text(l, color = p.text, fontSize = 12.sp)
                }
            }
        }
        Segmented("Façon de travailler", listOf("Planifier", "Construire", "Autonome"), way, p) { way = it }
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.surface2).padding(horizontal = 14.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Me demander avant d'agir", color = p.text, fontSize = 15.sp)
                Text(if (ask) "commandes, fichiers hors du projet" else "Po fait tout sans demander", color = p.dim, fontSize = 12.sp)
            }
            Switch(ask, { ask = it }, colors = themedSwitch(p))
        }
        Segmented("Réflexion", listOf("Rapide", "Normale", "Poussée", "Max"), think, p) { think = it }
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.surface2).clickable {}.padding(14.dp)) {
            Text("Modèle", color = p.dim, fontSize = 14.sp, modifier = Modifier.weight(1f))
            Text("Qwen 3.8 Flash · tient ✓", color = p.text, fontSize = 14.sp)
        }
        Pill("Tout Po  ↑", p.surface2, p.text, Modifier.fillMaxWidth(), onClick = onAll)
    }
}

/** Deck, second step: everything Po can do, search at the bottom (under the thumb). */
@Composable
private fun AllOfPo(p: Palette) {
    var query by remember { mutableStateOf("") }
    Column(Modifier.fillMaxHeight(0.92f).padding(horizontal = 16.dp)) {
        Text("Tout Po", color = p.text, fontSize = 22.sp, fontWeight = FontWeight.Bold)
        Box(Modifier.weight(1f)) { SettingsList(p, contentPadding = PaddingValues(0.dp)) }
        Row(Modifier.fillMaxWidth().padding(vertical = 10.dp).clip(RoundedCornerShape(22.dp)).background(p.surface2).padding(horizontal = 16.dp, vertical = 12.dp)) {
            Box(Modifier.weight(1f)) {
                if (query.isEmpty()) Text("Chercher une fonction, ou « / » pour les commandes", color = p.faint, fontSize = 15.sp)
                BasicTextField(query, { query = it }, textStyle = TextStyle(color = p.text, fontSize = 15.sp), cursorBrush = SolidColor(p.accent), singleLine = true, modifier = Modifier.fillMaxWidth())
            }
        }
        Spacer(Modifier.navigationBarsPadding())
    }
}

@Composable
private fun Segmented(title: String, options: List<String>, selected: Int, p: Palette, onPick: (Int) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(title, color = p.dim, fontSize = 13.sp)
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.surface2).padding(4.dp)) {
            options.forEachIndexed { i, o ->
                Text(o, color = if (i == selected) p.onAccent else p.text, fontSize = 14.sp, fontWeight = FontWeight.Medium, textAlign = TextAlign.Center,
                    modifier = Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).background(if (i == selected) p.accent else Color.Transparent).clickable { onPick(i) }.padding(vertical = 10.dp))
            }
        }
    }
}

/** The test zone: the trial's own build, framed in lilac, with what to check and the verdict under the thumb; "↩ Ma session" always there. */
@Composable
private fun TestZone(demo: DemoState, idea: DIdea, p: Palette, onBack: () -> Unit) {
    val checks = remember { mutableListOf(false, false, false).let { androidx.compose.runtime.mutableStateListOf(*it.toTypedArray()) } }
    Column(Modifier.fillMaxSize().background(p.bg).border(4.dp, p.accent2.copy(alpha = 0.5f)).statusBarsPadding().navigationBarsPadding()) {
        Row(Modifier.fillMaxWidth().background(p.accent2.copy(alpha = 0.18f)).padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("ZONE D'ESSAI · #${idea.id}", color = p.accent2, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                Text(idea.title, color = p.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Pill("↩ Ma session", p.surface, p.text) { onBack() }
        }
        Column(Modifier.weight(1f).padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("Ce Po-ci est la version modifiée, dans un dossier à part : ton Po n'est pas touché.", color = p.dim, fontSize = 14.sp)
            Text("À vérifier", color = p.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
            listOf("La miniature de la GIF s'anime", "En plein écran aussi", "Une image fixe reste fixe").forEachIndexed { i, c ->
                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(p.surface).clickable { checks[i] = !checks[i] }.padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(22.dp).clip(RoundedCornerShape(6.dp)).background(if (checks[i]) p.accent else p.surface2), contentAlignment = Alignment.Center) { if (checks[i]) Text("✓", color = p.onAccent, fontSize = 13.sp) }
                    Spacer(Modifier.width(12.dp))
                    Text(c, color = p.text, fontSize = 15.sp)
                }
            }
        }
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Pill("Garder", if (checks.all { it }) p.accent else p.surface2, if (checks.all { it }) p.onAccent else p.text, Modifier.weight(1f)) { demo.setIdea(idea.id, IdeaStatus.Kept); onBack() }
                Pill("Plus tard", p.surface2, p.text, Modifier.weight(1f)) { demo.setIdea(idea.id, IdeaStatus.Later); onBack() }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Pill("Retoucher", p.surface2, p.accent2, Modifier.weight(1f)) {}
                Pill("Annuler", p.surface2, p.err, Modifier.weight(1f)) { demo.setIdea(idea.id, IdeaStatus.Undone); onBack() }
            }
        }
    }
}
