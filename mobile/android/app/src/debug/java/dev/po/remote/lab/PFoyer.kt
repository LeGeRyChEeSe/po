package dev.po.remote.lab

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private enum class Place { Conversation, Labs, Pc, Settings }

/**
 * Concept B, "Foyer": the conversation is home and stays calm. A tide line above the input says
 * what Po does and is a gesture pad: drag right for the places, left for the activity, up for the
 * controls. Decisions (approvals, questions, verdicts) always land in the same card above the input.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FoyerDesign(demo: DemoState, dark: Boolean) {
    val p = riceMatcha(dark)
    val haptic = LocalHapticFeedback.current
    var place by remember { mutableStateOf(Place.Conversation) }
    var drawer by remember { mutableStateOf(false) }
    var activity by remember { mutableStateOf(false) }
    var controls by remember { mutableStateOf(false) }
    var expert by remember { mutableStateOf(false) }
    var tools by remember { mutableStateOf<DRow.Tools?>(null) }
    var idea by remember { mutableStateOf<DIdea?>(null) }
    var live by remember { mutableStateOf<DIdea?>(null) }

    BackHandler(enabled = drawer || activity || live != null || place != Place.Conversation) {
        when {
            drawer -> drawer = false
            activity -> activity = false
            live != null -> live = null
            else -> place = Place.Conversation
        }
    }

    Box(Modifier.fillMaxSize().background(p.bg)) {
        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().imePadding()) {
            // The top bar: places, where we are, the memory ring. A drag on it opens the places too.
            Row(
                Modifier.fillMaxWidth().pointerInput(Unit) { detectDragGestures { _, d -> if (d.x > 14) drawer = true } }.padding(horizontal = 8.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(44.dp).clip(CircleShape).clickable { drawer = true }, contentAlignment = Alignment.Center) {
                    Text("☰", color = p.text, fontSize = 20.sp)
                    if (demo.approval != null || demo.labsRunning) Box(Modifier.align(Alignment.TopEnd).padding(8.dp).size(7.dp).clip(CircleShape).background(if (demo.approval != null) p.warn else p.accent2))
                }
                Column(Modifier.weight(1f).padding(horizontal = 6.dp)) {
                    Text(
                        when (place) { Place.Conversation -> demo.sessions[0].title; Place.Labs -> "Po Labs"; Place.Pc -> "Mon PC"; Place.Settings -> "Réglages" },
                        color = p.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    if (place == Place.Conversation) Text("studio-video · Qwen 3.8", color = p.faint, fontSize = 12.sp)
                }
                if (place == Place.Conversation) MemoryRing(0.68f, p) { place = Place.Pc }
            }
            Box(Modifier.weight(1f)) {
                when (place) {
                    Place.Conversation -> Conversation(demo, p, Modifier.fillMaxSize(), PaddingValues(horizontal = 20.dp, vertical = 12.dp)) { tools = it }
                    Place.Labs -> LabsSpace(demo, p, Modifier.fillMaxSize(), PaddingValues(horizontal = 16.dp, vertical = 8.dp)) { idea = it }
                    Place.Pc -> LazyColumn(contentPadding = PaddingValues(16.dp)) { item { PcPanel(demo, p) } }
                    Place.Settings -> Column {
                        Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text("Mode expert", color = p.text, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                                Text("Montre les noms de modèles, les chemins, les jetons et les commandes", color = p.dim, fontSize = 12.sp)
                            }
                            Switch(expert, { expert = it }, colors = themedSwitch(p))
                        }
                        SettingsList(p, Modifier.weight(1f))
                    }
                }
            }
            if (place == Place.Conversation) {
                Column(Modifier.padding(horizontal = 12.dp)) {
                    // The decision dock: whatever needs the user, always here, under the thumb.
                    demo.approval?.let { ApprovalCard(it, p, demo::approve, Modifier.padding(bottom = 8.dp)) }
                    TideLine(demo, p, onRight = { haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove); drawer = true },
                        onLeft = { haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove); activity = true },
                        onUp = { controls = true }, onChip = { when (it) { "labs" -> place = Place.Labs; else -> activity = true } })
                    Composer(demo, p, Modifier.padding(bottom = 6.dp), onPlus = { controls = true })
                }
            }
        }

        // The places, from the left (opened by ☰, the top bar or the tide line: never by the edge).
        AnimatedVisibility(drawer, enter = fadeIn(), exit = fadeOut()) { Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.45f)).clickable { drawer = false }) }
        AnimatedVisibility(drawer, enter = slideInHorizontally { -it }, exit = slideOutHorizontally { -it }) {
            Places(demo, p, onPlace = { place = it; drawer = false }, onSession = { place = Place.Conversation; drawer = false })
        }
        // The activity, from the right: helpers, scripts, goals.
        AnimatedVisibility(activity, enter = fadeIn(), exit = fadeOut()) { Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.45f)).clickable { activity = false }) }
        AnimatedVisibility(activity, enter = slideInHorizontally { it }, exit = slideOutHorizontally { it }, modifier = Modifier.align(Alignment.CenterEnd)) {
            Column(Modifier.fillMaxHeight().fillMaxWidth(0.86f).clip(RoundedCornerShape(topStart = 28.dp, bottomStart = 28.dp)).background(p.surface).statusBarsPadding().navigationBarsPadding().padding(top = 16.dp)) {
                Text("Activité", color = p.text, fontSize = 22.sp, fontWeight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp))
                Text("Ce que Po fait en ce moment, à côté de la conversation", color = p.dim, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp))
                AgentsList(demo, p, Modifier.weight(1f))
                Column(Modifier.padding(16.dp).fillMaxWidth().clip(RoundedCornerShape(p.radius)).background(p.surface2).padding(14.dp)) {
                    Text("Objectifs de la tâche · 2/3", color = p.text, fontWeight = FontWeight.SemiBold)
                    Text("✓ Les tests du watchdog passent\n✓ La RAM ne dépasse pas 60 Go\n○ Une génération complète sans arrêt", color = p.dim, fontSize = 14.sp, lineHeight = 22.sp)
                }
            }
        }
        if (live != null) Box(Modifier.statusBarsPadding()) { LabsLive(demo, live!!, p) { live = null } }
    }

    if (controls) {
        ModalBottomSheet(onDismissRequest = { controls = false }, containerColor = p.surface) {
            ControlPanel(p)
        }
    }
    tools?.let { t -> ModalBottomSheet(onDismissRequest = { tools = null }, containerColor = p.surface) { Box(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) { ToolsDetail(t, p) } } }
    idea?.let { i -> ModalBottomSheet(onDismissRequest = { idea = null }, containerColor = p.surface) { IdeaCard(demo, i, p, onLive = { idea = null; live = i }, onClose = { idea = null }) } }
}

/** The tide line: what Po does, a few chips that matter now, and a pad for the three gestures. */
@Composable
private fun TideLine(demo: DemoState, p: Palette, onRight: () -> Unit, onLeft: () -> Unit, onUp: () -> Unit, onChip: (String) -> Unit) {
    var total by remember { mutableStateOf(androidx.compose.ui.geometry.Offset.Zero) }
    Row(
        Modifier.fillMaxWidth().height(44.dp).pointerInput(Unit) {
            detectDragGestures(onDragStart = { total = androidx.compose.ui.geometry.Offset.Zero }, onDragEnd = {
                when {
                    total.y < -40 && kotlin.math.abs(total.y) > kotlin.math.abs(total.x) -> onUp()
                    total.x > 60 -> onRight()
                    total.x < -60 -> onLeft()
                }
            }) { change, d -> change.consume(); total += d }
        },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (demo.running) Dots(p.accent) else Box(Modifier.size(8.dp).clip(CircleShape).background(p.ok))
        Spacer(Modifier.width(10.dp))
        Text(if (demo.running) "Po travaille · 2 min" else "Po t'écoute", color = p.dim, fontSize = 14.sp, modifier = Modifier.weight(1f))
        if (demo.labsRunning) Chip("Labs #12", p.accent2, p) { onChip("labs") }
        val n = demo.agents.count { it.running }
        if (n > 0) { Spacer(Modifier.width(6.dp)); Chip("$n assistant", p.accent, p) { onChip("agents") } }
    }
}

@Composable
private fun Chip(label: String, color: Color, p: Palette, onClick: () -> Unit) {
    Text(label, color = color, fontSize = 12.sp, fontWeight = FontWeight.SemiBold,
        modifier = Modifier.clip(RoundedCornerShape(12.dp)).background(color.copy(alpha = 0.14f)).clickable(onClick = onClick).padding(horizontal = 10.dp, vertical = 5.dp))
}

@Composable
private fun MemoryRing(fraction: Float, p: Palette, onClick: () -> Unit) {
    Box(Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        androidx.compose.material3.CircularProgressIndicator(progress = { fraction }, modifier = Modifier.size(24.dp), color = if (fraction > 0.85f) p.err else p.accent, trackColor = p.surface2, strokeWidth = 3.dp)
    }
}

@Composable
private fun Places(demo: DemoState, p: Palette, onPlace: (Place) -> Unit, onSession: () -> Unit) {
    Column(Modifier.fillMaxHeight().fillMaxWidth(0.86f).clip(RoundedCornerShape(topEnd = 28.dp, bottomEnd = 28.dp)).background(p.surface).statusBarsPadding().navigationBarsPadding().padding(vertical = 16.dp)) {
        Row(Modifier.padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("🐼", fontSize = 26.sp)
            Spacer(Modifier.width(10.dp))
            Text("Po", color = p.text, fontSize = 24.sp, fontWeight = FontWeight.Black)
        }
        Spacer(Modifier.height(16.dp))
        PlaceRow("Po Labs", if (demo.labsRunning) "améliore Po · #12" else "se repose", p.accent2, p) { onPlace(Place.Labs) }
        PlaceRow("Mon PC", "Qwen 3.8 · mémoire 68 %", p.ok, p) { onPlace(Place.Pc) }
        PlaceRow("Réglages", "tout Po, en mots simples", p.faint, p) { onPlace(Place.Settings) }
        Text("Conversations", color = p.faint, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 20.dp, top = 18.dp, bottom = 4.dp))
        LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(horizontal = 8.dp)) { items(demo.sessions) { SessionRow(it, p, onSession) } }
        Pill("+  Nouvelle conversation", p.accent, p.onAccent, Modifier.fillMaxWidth().padding(horizontal = 16.dp)) { onSession() }
    }
}

@Composable
private fun PlaceRow(title: String, sub: String, color: Color, p: Palette, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp).clip(RoundedCornerShape(18.dp)).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(10.dp).clip(CircleShape).background(color))
        Spacer(Modifier.width(14.dp))
        Column {
            Text(title, color = p.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
            Text(sub, color = p.dim, fontSize = 13.sp)
        }
    }
}

/** The control panel, risen from the input: attach, then the few choices that change a reply. */
@Composable
private fun ControlPanel(p: Palette) {
    Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            listOf("📷" to "Photo", "🖼" to "Galerie", "📄" to "Fichier", "🎙" to "Dicter").forEach { (g, l) ->
                Column(Modifier.weight(1f).clip(RoundedCornerShape(18.dp)).background(p.surface2).clickable {}.padding(vertical = 14.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(g, fontSize = 22.sp); Text(l, color = p.text, fontSize = 13.sp)
                }
            }
        }
        Choice("Façon de travailler", listOf("Planifier", "Construire", "Autonome"), 1, p)
        Choice("Réflexion", listOf("Rapide", "Normale", "Poussée", "Max"), 1, p)
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).border(1.dp, p.line, RoundedCornerShape(16.dp)).padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Me demander avant d'agir", color = p.text, fontSize = 15.sp)
                Text("commandes, fichiers hors du projet", color = p.dim, fontSize = 12.sp)
            }
            Switch(true, {}, colors = themedSwitch(p))
        }
        Text("Plus d'options  ›", color = p.accent, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun Choice(title: String, options: List<String>, selected: Int, p: Palette) {
    var sel by remember { mutableStateOf(selected) }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(title, color = p.dim, fontSize = 13.sp)
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.surface2).padding(4.dp)) {
            options.forEachIndexed { i, o ->
                Text(o, color = if (i == sel) p.onAccent else p.text, fontSize = 14.sp, fontWeight = FontWeight.Medium,
                    modifier = Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).background(if (i == sel) p.accent else Color.Transparent).clickable { sel = i }.padding(vertical = 10.dp),
                    textAlign = androidx.compose.ui.text.style.TextAlign.Center)
            }
        }
    }
}
