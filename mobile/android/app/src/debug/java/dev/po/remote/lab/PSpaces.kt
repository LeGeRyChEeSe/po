package dev.po.remote.lab

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

private val SPACES = listOf("Accueil" to "⌂", "Session" to "✦", "Équipe" to "☷", "Labo" to "⚗", "PC" to "▣")

/**
 * Concept A, "Spaces": five full-screen rooms on one track. Sideways on the content = where,
 * pull the dock up = controls (the Deck, then all of Po), pull the header down = everything alive.
 */
@OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3Api::class)
@Composable
fun SpacesDesign(demo: DemoState, dark: Boolean) {
    val p = inkBamboo(dark)
    val pager = rememberPagerState(initialPage = 1) { SPACES.size }
    val scope = rememberCoroutineScope()
    val haptic = LocalHapticFeedback.current
    var deck by remember { mutableIntStateOf(0) }
    var panorama by remember { mutableStateOf(false) }
    var tools by remember { mutableStateOf<DRow.Tools?>(null) }
    var idea by remember { mutableStateOf<DIdea?>(null) }
    var live by remember { mutableStateOf<DIdea?>(null) }
    fun go(page: Int) = scope.launch { pager.animateScrollToPage(page) }

    BackHandler(enabled = live != null || panorama || pager.currentPage != 1) {
        when {
            live != null -> live = null
            panorama -> panorama = false
            else -> go(1)
        }
    }

    Box(Modifier.fillMaxSize().background(p.bg)) {
        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
            // The header: pulled down, it drops the Panorama.
            Row(
                Modifier.fillMaxWidth().pointerInput(Unit) {
                    detectVerticalDragGestures { _, dy -> if (dy > 12) panorama = true }
                }.padding(horizontal = 20.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(SPACES[pager.currentPage].first, color = p.text, fontSize = 26.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                Box(Modifier.clip(RoundedCornerShape(14.dp)).background(p.surface2).clickable { panorama = true }.padding(horizontal = 12.dp, vertical = 6.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Pulse(p.accent, 7.dp)
                        Spacer(Modifier.width(6.dp))
                        Text("3 en direct", color = p.dim, fontSize = 13.sp)
                    }
                }
            }
            HorizontalPager(pager, Modifier.weight(1f), beyondViewportPageCount = 1) { page ->
                when (page) {
                    0 -> HomeSpace(demo, p) { go(1) }
                    1 -> SessionSpace(demo, p) { tools = it }
                    2 -> Column(Modifier.fillMaxSize()) {
                        AgentsList(demo, p, Modifier.weight(1f), PaddingValues(horizontal = 16.dp, vertical = 8.dp))
                    }
                    3 -> LabsSpace(demo, p, Modifier.fillMaxSize(), PaddingValues(horizontal = 16.dp, vertical = 8.dp)) { idea = it }
                    else -> LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        item { PcPanel(demo, p) }
                        item { Text("Les modèles de ce PC", color = p.text, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, modifier = Modifier.padding(top = 8.dp)) }
                        items(listOf("Qwen 3.8 Flash Next · qualité élevée" to "chargé", "Qwen 3.5 9B · rapide, 2e carte" to "prêt", "Gemma 4 E4B · très léger" to "prêt")) { (m, s) ->
                            Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius)).background(p.surface).padding(14.dp)) {
                                Text(m, color = p.text, fontSize = 15.sp, modifier = Modifier.weight(1f))
                                Text(s, color = if (s == "chargé") p.ok else p.dim, fontSize = 13.sp)
                            }
                        }
                    }
                }
            }
            Dock(pager.currentPage, demo, p, onGo = { i -> haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove); go(i) }, onPullUp = { deck = 1 })
        }

        AnimatedVisibility(panorama, enter = slideInVertically { -it } + fadeIn(), exit = slideOutVertically { -it } + fadeOut()) {
            Panorama(demo, p, onClose = { panorama = false }, onGo = { panorama = false; go(it) })
        }
        if (live != null) LabsLive(demo, live!!, p) { live = null }
    }

    if (deck > 0) {
        ModalBottomSheet(onDismissRequest = { deck = 0 }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = deck == 2), containerColor = p.surface) {
            Deck(p, pager.currentPage, all = deck == 2, onAll = { deck = 2 })
        }
    }
    tools?.let { t ->
        ModalBottomSheet(onDismissRequest = { tools = null }, containerColor = p.surface) {
            Box(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) { ToolsDetail(t, p) }
        }
    }
    idea?.let { i ->
        ModalBottomSheet(onDismissRequest = { idea = null }, containerColor = p.surface) {
            IdeaCard(demo, i, p, onLive = { idea = null; live = i }, onClose = { idea = null })
        }
    }
}

/** The dock: five rooms; a tap goes there, a finger dragged along it scrubs through them, pulled up it opens the Deck. */
@Composable
private fun Dock(current: Int, demo: DemoState, p: Palette, onGo: (Int) -> Unit, onPullUp: () -> Unit) {
    var width by remember { mutableIntStateOf(1) }
    Box(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp)) {
        Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(26.dp)).background(p.surface)) {
            Box(Modifier.fillMaxWidth().padding(top = 6.dp), contentAlignment = Alignment.Center) {
                Box(Modifier.size(width = 32.dp, height = 4.dp).clip(RoundedCornerShape(2.dp)).background(p.line))
            }
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 6.dp)
                    .pointerInput(Unit) {
                        width = size.width
                        var last = -1
                        detectDragGestures { change, drag ->
                            if (drag.y < -18 && kotlin.math.abs(drag.y) > kotlin.math.abs(drag.x)) { onPullUp(); return@detectDragGestures }
                            val i = (change.position.x / size.width * SPACES.size).toInt().coerceIn(0, SPACES.lastIndex)
                            if (i != last) { last = i; onGo(i) }
                        }
                    },
            ) {
                SPACES.forEachIndexed { i, (label, glyph) ->
                    val on = i == current
                    Column(
                        Modifier.weight(1f).clip(RoundedCornerShape(18.dp)).background(if (on) p.accent.copy(alpha = 0.16f) else p.surface).clickable { onGo(i) }.padding(vertical = 8.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Box {
                            Text(glyph, color = if (on) p.accent else p.dim, fontSize = 20.sp)
                            val badge = when (i) {
                                1 -> if (demo.approval != null) p.warn else null
                                3 -> if (demo.labsRunning) p.accent2 else null
                                2 -> if (demo.agents.any { it.running }) p.accent else null
                                else -> null
                            }
                            if (badge != null) Box(Modifier.align(Alignment.TopEnd).padding(start = 18.dp).size(8.dp).clip(CircleShape).background(badge))
                        }
                        Text(label, color = if (on) p.text else p.dim, fontSize = 11.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun HomeSpace(demo: DemoState, p: Palette, onOpen: () -> Unit) {
    Box(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp)) {
            item { Text("En cours", color = p.dim, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 12.dp, top = 4.dp, bottom = 4.dp)) }
            items(demo.sessions.filter { it.state == SessionState.Running || it.state == SessionState.Waiting }) { SessionRow(it, p, onOpen) }
            item {
                Text("Projets", color = p.dim, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 12.dp, top = 16.dp, bottom = 8.dp))
                FlowRow(Modifier.padding(horizontal = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    demo.projects.forEach { pr ->
                        Row(Modifier.clip(RoundedCornerShape(16.dp)).background(p.surface).clickable {}.padding(horizontal = 14.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                            Text(pr.emoji, fontSize = 16.sp)
                            Spacer(Modifier.width(8.dp))
                            Text(pr.name, color = p.text, fontSize = 14.sp)
                            if (pr.live > 0) { Spacer(Modifier.width(6.dp)); Pulse(p.accent, 6.dp) }
                        }
                    }
                }
            }
            item { Text("Récentes", color = p.dim, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 12.dp, top = 16.dp, bottom = 4.dp)) }
            items(demo.sessions.filter { it.state != SessionState.Running && it.state != SessionState.Waiting }) { SessionRow(it, p, onOpen) }
            item { Spacer(Modifier.height(80.dp)) }
        }
        Pill("+  Nouvelle session", p.accent, p.onAccent, Modifier.align(Alignment.BottomEnd).padding(16.dp)) {}
    }
}

@Composable
private fun SessionSpace(demo: DemoState, p: Palette, onTools: (DRow.Tools) -> Unit) {
    val live = demo.sessions.filter { it.state == SessionState.Running || it.state == SessionState.Waiting }
    var shown by remember { mutableIntStateOf(0) }
    Column(Modifier.fillMaxSize().imePadding()) {
        Text(live.getOrNull(shown)?.title ?: "", color = p.dim, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(horizontal = 20.dp))
        Conversation(demo, p, Modifier.weight(1f), PaddingValues(horizontal = 20.dp, vertical = 12.dp), onTools)
        Column(Modifier.padding(horizontal = 12.dp)) {
            demo.approval?.let { ApprovalCard(it, p, demo::approve, Modifier.padding(bottom = 8.dp)) }
            // The Pulse line: what Po does, and a swipe on it goes to the next live conversation.
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).pointerInput(live.size) {
                    var moved = 0f
                    detectHorizontalDragGestures(onDragEnd = {
                        if (moved < -60) shown = (shown + 1) % live.size.coerceAtLeast(1)
                        if (moved > 60) shown = (shown - 1 + live.size) % live.size.coerceAtLeast(1)
                        moved = 0f
                    }) { _, dx -> moved += dx }
                },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.weight(1f)) { WorkLine(demo, p) }
                Text("${shown + 1}/${live.size} ‹›", color = p.faint, fontSize = 12.sp, modifier = Modifier.padding(end = 8.dp))
            }
            Composer(demo, p, Modifier.padding(bottom = 4.dp))
        }
    }
}

/** Pulled down from the header: everything alive right now, to jump to. */
@Composable
private fun Panorama(demo: DemoState, p: Palette, onClose: () -> Unit, onGo: (Int) -> Unit) {
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(bottomStart = 28.dp, bottomEnd = 28.dp)).background(p.surface).statusBarsPadding()
            .pointerInput(Unit) { detectVerticalDragGestures { _, dy -> if (dy < -12) onClose() } }.padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("En ce moment", color = p.text, fontSize = 22.sp, fontWeight = FontWeight.Bold)
        PanoramaRow("Po travaille", "Interruptions prématurées de Po", p.accent, p) { onGo(1) }
        PanoramaRow("Attend ta réponse", "Refonte de l'app mobile : cargo build ?", p.warn, p) { onGo(1) }
        PanoramaRow("Po Labs", "#12 Course sur la langue · compile (2/3)", p.accent2, p) { onGo(3) }
        PanoramaRow("Équipe", "Explorateur lit guardian.rs", p.accent, p) { onGo(2) }
        PanoramaRow("PC-BUREAU", "Qwen 3.8 · mémoire 68 % · RAM 52/64 Go", p.ok, p) { onGo(4) }
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            Box(Modifier.size(width = 40.dp, height = 4.dp).clip(RoundedCornerShape(2.dp)).background(p.line))
        }
    }
}

@Composable
private fun PanoramaRow(state: String, what: String, color: androidx.compose.ui.graphics.Color, p: Palette, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.surface2).clickable(onClick = onClick).padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
        Pulse(color)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(state, color = color, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
            Text(what, color = p.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** The Deck: the quick settings of the room, then all of Po. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Deck(p: Palette, space: Int, all: Boolean, onAll: () -> Unit) {
    Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Réglages rapides · ${SPACES[space].first}", color = p.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
        val tiles = listOf("Façon de travailler" to "Prudent", "Réflexion" to "Moyenne", "Modèle" to "Qwen 3.8", "Méthode" to "Auto", "Réponses" to "L'essentiel", "Tout mettre en pause" to "")
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp), maxItemsInEachRow = 3) {
            tiles.forEach { (k, v) ->
                Column(Modifier.weight(1f).clip(RoundedCornerShape(18.dp)).background(if (v.isEmpty()) p.warn.copy(alpha = 0.15f) else p.surface2).clickable {}.padding(12.dp)) {
                    Text(k, color = p.dim, fontSize = 12.sp, maxLines = 2)
                    if (v.isNotEmpty()) Text(v, color = p.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                }
            }
        }
        if (!all) Pill("Tout Po  ›", p.surface2, p.text, Modifier.fillMaxWidth(), onClick = onAll)
        else Box(Modifier.height(480.dp)) { SettingsList(p, contentPadding = PaddingValues(0.dp)) }
    }
}
