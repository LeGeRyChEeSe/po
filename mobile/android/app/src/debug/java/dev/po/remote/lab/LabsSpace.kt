package dev.po.remote.lab

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Po Labs as a space of its own: what it does now on top, then the ideas in the order they will
 * be done (hold one and drag it to change its place), then what is done. Each idea opens its card
 * with its sessions and what can be done with it.
 */
@Composable
fun LabsSpace(demo: DemoState, p: Palette, modifier: Modifier = Modifier, contentPadding: PaddingValues = PaddingValues(16.dp), onOpenIdea: (DIdea) -> Unit) {
    val list = rememberLazyListState()
    val haptic = LocalHapticFeedback.current
    var dragging by remember { mutableStateOf<Int?>(null) }
    var dragY by remember { mutableFloatStateOf(0f) }
    val open = demo.ideas.filter { it.status in setOf(IdeaStatus.Working, IdeaStatus.Queued, IdeaStatus.Held) }
    val waiting = demo.ideas.filter { it.status in setOf(IdeaStatus.Trial, IdeaStatus.Later) }
    val done = demo.ideas.filter { it.status in setOf(IdeaStatus.Kept, IdeaStatus.Undone) }
    LazyColumn(modifier, state = list, contentPadding = contentPadding, verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item { LabsNow(demo, p, onOpenIdea) }
        if (waiting.isNotEmpty()) {
            item { Section("À essayer", "${waiting.size}", p) }
            itemsIndexed(waiting, key = { _, it -> "w${it.id}" }) { _, idea -> IdeaRow(idea, p, null) { onOpenIdea(idea) } }
        }
        item { Section("Prochaines idées", "maintenir pour déplacer", p) }
        itemsIndexed(open, key = { _, it -> "o${it.id}" }) { i, idea ->
            val lifted = dragging == i
            Box(
                Modifier
                    .graphicsLayer { if (lifted) { translationY = dragY; scaleX = 1.03f; scaleY = 1.03f } }
                    .then(if (lifted) Modifier.shadow(12.dp, RoundedCornerShape(p.radius)) else Modifier)
                    .pointerInput(idea.id) {
                        detectDragGesturesAfterLongPress(
                            onDragStart = { haptic.performHapticFeedback(HapticFeedbackType.LongPress); dragging = i; dragY = 0f },
                            onDragEnd = { dragging = null; dragY = 0f },
                            onDragCancel = { dragging = null; dragY = 0f },
                        ) { change, amount ->
                            change.consume()
                            dragY += amount.y
                            val from = dragging ?: return@detectDragGesturesAfterLongPress
                            val step = size.height + 10.dp.toPx()
                            val target = (from + (dragY / step).toInt()).coerceIn(0, open.lastIndex)
                            if (target != from) {
                                demo.moveIdea(demo.ideas.indexOf(open[from]), demo.ideas.indexOf(open[target]))
                                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                dragY -= (target - from) * step
                                dragging = target
                            }
                        }
                    },
            ) { IdeaRow(idea, p, i + 1) { onOpenIdea(idea) } }
        }
        if (done.isNotEmpty()) {
            item { Section("Déjà faites", "${done.size}", p) }
            itemsIndexed(done, key = { _, it -> "d${it.id}" }) { _, idea -> IdeaRow(idea, p, null) { onOpenIdea(idea) } }
        }
        item { Spacer(Modifier.height(80.dp)) }
    }
}

/** What Po Labs does right now, in plain words, with the one action that matters. */
@Composable
fun LabsNow(demo: DemoState, p: Palette, onOpenIdea: (DIdea) -> Unit) {
    val working = demo.ideas.firstOrNull { it.status == IdeaStatus.Working }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius + 4.dp)).background(p.surface).border(1.dp, p.line, RoundedCornerShape(p.radius + 4.dp))
            .clickable(enabled = working != null) { working?.let(onOpenIdea) }.padding(16.dp).animateContentSize(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (working != null && demo.labsRunning) Pulse(p.accent, 10.dp) else Box(Modifier.size(10.dp).clip(CircleShape).background(p.faint))
            Spacer(Modifier.width(10.dp))
            Text(
                when {
                    working == null -> "Po Labs se repose"
                    demo.labsRunning -> "Po Labs améliore Po"
                    else -> "Po Labs est en pause"
                },
                color = p.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold,
            )
        }
        if (working != null) {
            Text("#${working.id} · ${working.title}", color = p.text, fontSize = 15.sp)
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (demo.labsRunning) Dots(p.accent, 5.dp)
                Spacer(Modifier.width(8.dp))
                Text("${working.step ?: ""} · ${working.elapsed ?: ""}", color = p.dim, fontSize = 13.sp)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Pill("Voir en direct", p.accent, p.onAccent, Modifier.weight(1f)) { onOpenIdea(working) }
                Pill(if (demo.labsRunning) "Pause" else "Reprendre", p.surface2, p.text, Modifier.weight(1f)) { demo.labsRunning = !demo.labsRunning }
            }
        } else {
            Text("Parle de Po pendant une session (« ce bouton devrait… ») : l'idée arrive ici, Po Labs la réalise quand le PC est libre.", color = p.dim, fontSize = 14.sp)
        }
    }
}

@Composable
private fun Section(title: String, hint: String, p: Palette) {
    Row(Modifier.fillMaxWidth().padding(top = 10.dp, bottom = 2.dp), verticalAlignment = Alignment.Bottom) {
        Text(title, color = p.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        Text(hint, color = p.faint, fontSize = 12.sp)
    }
}

@Composable
fun IdeaRow(idea: DIdea, p: Palette, place: Int?, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius)).background(p.surface).clickable(onClick = onClick).padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(30.dp).clip(CircleShape).background(ideaColor(idea.status, p).copy(alpha = 0.18f)), contentAlignment = Alignment.Center) {
            if (idea.status == IdeaStatus.Working) Pulse(p.accent) else Text(place?.toString() ?: "•", color = ideaColor(idea.status, p), fontWeight = FontWeight.Bold, fontSize = 13.sp)
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(idea.title, color = if (idea.status == IdeaStatus.Held) p.dim else p.text, fontSize = 15.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(ideaLabel(idea.status), color = ideaColor(idea.status, p), fontSize = 12.sp, fontWeight = FontWeight.Medium)
                Text(" · ${idea.kind} · #${idea.id}", color = p.faint, fontSize = 12.sp)
            }
        }
        if (place != null) Icon(Icons.Default.Menu, "Déplacer", Modifier.size(18.dp), tint = p.faint)
    }
}

/** One idea: what it is, where it stands, its sessions, and what can be done with it. */
@Composable
fun IdeaCard(demo: DemoState, idea: DIdea, p: Palette, onLive: () -> Unit, onClose: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp).padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(ideaLabel(idea.status).uppercase(), color = ideaColor(idea.status, p), fontSize = 12.sp, fontWeight = FontWeight.Bold)
        Text(idea.title, color = p.text, fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
        Text("#${idea.id} · ${idea.kind} · noté le ${idea.date}", color = p.faint, fontSize = 13.sp)
        if (idea.testPlan.isNotBlank()) {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(p.surface2).padding(12.dp)) {
                Text("Comment l'essayer", color = p.accent2, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                Text(idea.testPlan, color = p.text, fontSize = 14.sp)
            }
        }
        if (idea.sessions > 0 || idea.status == IdeaStatus.Working) {
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).border(1.dp, p.line, RoundedCornerShape(14.dp)).clickable { onLive() }.padding(12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (idea.status == IdeaStatus.Working) Pulse(p.accent) else Box(Modifier.size(8.dp).clip(CircleShape).background(p.faint))
                Spacer(Modifier.width(10.dp))
                Text(if (idea.status == IdeaStatus.Working) "Session en cours · voir en direct" else "Relire la session de travail (${idea.sessions})", color = p.text, fontSize = 15.sp, modifier = Modifier.weight(1f))
                Text("›", color = p.faint, fontSize = 20.sp)
            }
        }
        when (idea.status) {
            IdeaStatus.Queued, IdeaStatus.Held -> {
                Pill("Démarrer maintenant", p.accent, p.onAccent, Modifier.fillMaxWidth()) { demo.startIdea(idea.id); onClose() }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Pill(if (idea.status == IdeaStatus.Held) "Remettre en file" else "Mettre en attente", p.surface2, p.text, Modifier.weight(1f)) {
                        demo.setIdea(idea.id, if (idea.status == IdeaStatus.Held) IdeaStatus.Queued else IdeaStatus.Held); onClose()
                    }
                    Pill("Retirer", p.surface2, p.err, Modifier.weight(1f)) { demo.ideas.removeAll { it.id == idea.id }; onClose() }
                }
            }
            IdeaStatus.Trial, IdeaStatus.Later -> {
                Pill("Tester maintenant", p.accent, p.onAccent, Modifier.fillMaxWidth()) { onLive() }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Pill("Garder", p.ok, p.onAccent, Modifier.weight(1f)) { demo.setIdea(idea.id, IdeaStatus.Kept); onClose() }
                    Pill("Annuler", p.surface2, p.err, Modifier.weight(1f)) { demo.setIdea(idea.id, IdeaStatus.Undone); onClose() }
                }
                if (idea.status == IdeaStatus.Trial) Pill("Plus tard (garder le travail de côté)", p.surface2, p.text, Modifier.fillMaxWidth()) { demo.setIdea(idea.id, IdeaStatus.Later); onClose() }
            }
            IdeaStatus.Working -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Pill(if (demo.labsRunning) "Pause" else "Reprendre", p.surface2, p.text, Modifier.weight(1f)) { demo.labsRunning = !demo.labsRunning }
                Pill("Arrêter cette idée", p.surface2, p.err, Modifier.weight(1f)) { demo.setIdea(idea.id, IdeaStatus.Queued); onClose() }
            }
            else -> {}
        }
    }
}

/** Po Labs' session for one idea, followed live: the same conversation view, read-only, with a banner. */
@Composable
fun LabsLive(demo: DemoState, idea: DIdea, p: Palette, onBack: () -> Unit) {
    Column(Modifier.fillMaxSize().background(p.bg)) {
        Row(
            Modifier.fillMaxWidth().background(p.accent.copy(alpha = 0.14f)).clickable(onClick = onBack).padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("‹", color = p.accent, fontSize = 22.sp, fontWeight = FontWeight.Bold)
            Spacer(Modifier.width(10.dp))
            Column(Modifier.weight(1f)) {
                Text("Po Labs · #${idea.id}", color = p.accent, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                Text(idea.title, color = p.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Text("Retour", color = p.accent, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
        }
        val labsRows = remember {
            listOf(
                DRow.User("Implement this request of the notebook, and only this one: #${idea.id} ${idea.title}"),
                DRow.Thinking("Je repère où la langue est un état global et quels tests la changent.", 8),
                DRow.Tools("Cherché 2 motifs, lu 3 fichiers", listOf(DTool("Cherché", "set_lang", output = "11 résultats"), DTool("Lu", "crates/po-i18n/src/lib.rs"))),
                DRow.Assistant("La langue est un `AtomicU8` global : je sérialise les tests qui la changent avec un verrou partagé."),
                DRow.Tools("Modifié 2 fichiers", listOf(DTool("Modifié", "crates/po-i18n/src/lib.rs", diff = "+pub static TEST_LANG: Mutex<()> = Mutex::new(());"))),
                DRow.Tools("Compile Po (2/3)…", listOf(DTool("Exécute", "cargo build --release -p po -j 2")), running = true),
            )
        }
        val live = remember { DemoState(kotlinx.coroutines.MainScope()).apply { rows.clear(); rows.addAll(labsRows); queue.clear(); approval = null } }
        Conversation(live, p, Modifier.weight(1f))
        Text("Tu suis Po Labs en direct. Il travaille dans sa propre copie de Po : ton Po n'est pas touché tant que tu n'as pas gardé le changement.", color = p.faint, fontSize = 12.sp, modifier = Modifier.padding(16.dp))
    }
}
