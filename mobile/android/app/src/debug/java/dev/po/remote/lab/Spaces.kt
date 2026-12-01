package dev.po.remote.lab

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** A session in a list: its state as a coloured dot and words, its last line, its project. */
@Composable
fun SessionRow(s: DSession, p: Palette, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius)).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(10.dp)) {
            if (s.state == SessionState.Running) Pulse(stateColor(s.state, p), 10.dp)
            else Box(Modifier.size(10.dp).clip(CircleShape).background(stateColor(s.state, p)))
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(s.title, color = p.text, fontSize = 16.sp, fontWeight = if (s.unread) FontWeight.Bold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Text(s.updated, color = p.faint, fontSize = 12.sp)
            }
            Text(s.preview, color = if (s.state == SessionState.Waiting) p.warn else p.dim, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(s.project, color = p.faint, fontSize = 12.sp)
        }
    }
}

/** The helpers Po runs (sub-agents): each with its job, what it does now, its time. */
@Composable
fun AgentsList(demo: DemoState, p: Palette, modifier: Modifier = Modifier, contentPadding: PaddingValues = PaddingValues(16.dp)) {
    LazyColumn(modifier, contentPadding = contentPadding, verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            Text("Les assistants sont des copies de Po à qui il confie une partie du travail : chercher, relire, tester. Ils travaillent en même temps que lui.", color = p.dim, fontSize = 14.sp, modifier = Modifier.padding(bottom = 6.dp))
        }
        items(demo.agents) { a ->
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius)).background(p.surface).padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (a.running) Pulse(p.accent) else Box(Modifier.size(8.dp).clip(CircleShape).background(p.ok))
                    Spacer(Modifier.width(10.dp))
                    Text(a.name, color = p.text, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, modifier = Modifier.weight(1f))
                    Text(a.elapsed, color = p.faint, fontSize = 12.sp)
                }
                Text(a.task, color = p.text, fontSize = 14.sp)
                Text(a.step, color = if (a.running) p.accent else p.dim, fontSize = 13.sp)
            }
        }
        item {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius)).border(1.dp, p.line, RoundedCornerShape(p.radius)).padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("Profils d'assistants", color = p.text, fontWeight = FontWeight.SemiBold)
                Text("Explorateur · Planificateur · Bâtisseur · Vérificateur · Relecteur · Résumeur", color = p.dim, fontSize = 13.sp)
                Text("+ Créer un assistant en le décrivant", color = p.accent, fontSize = 14.sp, fontWeight = FontWeight.Medium, modifier = Modifier.padding(top = 6.dp))
            }
        }
    }
}

/** The PC: is it there, which model thinks, how full is the memory, how fast. */
@Composable
fun PcPanel(demo: DemoState, p: Palette, modifier: Modifier = Modifier) {
    val pc = demo.pc
    Column(modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius + 4.dp)).background(p.surface).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(10.dp).clip(CircleShape).background(if (pc.online) p.ok else p.err))
            Spacer(Modifier.width(10.dp))
            Text(pc.name, color = p.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            Text(if (pc.online) "en ligne" else "hors ligne", color = p.dim, fontSize = 13.sp)
        }
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(pc.model, color = p.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
            Text("sur ${pc.engine} · écrit ${pc.genSpeed.toInt()} mots-jetons/s · lit ${pc.readSpeed.toInt()}/s", color = p.dim, fontSize = 13.sp)
        }
        Meter("Mémoire de la conversation", pc.contextUsed.toFloat() / pc.contextWindow, "${pc.contextUsed / 1000}k / ${pc.contextWindow / 1000}k", p)
        Meter("RAM du PC", pc.ramUsedGb / pc.ramTotalGb, "${pc.ramUsedGb.toInt()} / ${pc.ramTotalGb.toInt()} Go", p)
        pc.gpus.forEach { g -> Meter(g.name, g.usedGb / g.totalGb, "${g.usedGb} / ${g.totalGb.toInt()} Go · ${g.temp}°", p) }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Pill("Changer de modèle", p.surface2, p.text, Modifier.weight(1f)) {}
            Pill("Libérer la mémoire", p.surface2, p.text, Modifier.weight(1f)) {}
        }
    }
}

@Composable
fun Meter(label: String, fraction: Float, value: String, p: Palette) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row {
            Text(label, color = p.dim, fontSize = 13.sp, modifier = Modifier.weight(1f))
            Text(value, color = p.text, fontSize = 13.sp)
        }
        Box(Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(4.dp)).background(p.surface2)) {
            val c = when { fraction > 0.85f -> p.err; fraction > 0.65f -> p.warn; else -> p.accent }
            Box(Modifier.fillMaxWidth(fraction.coerceIn(0f, 1f)).fillMaxHeight().clip(RoundedCornerShape(4.dp)).background(c))
        }
    }
}

/** Every setting of Po, in plain words, grouped: what used to be a command is a row here. */
val SETTINGS: List<Pair<String, List<Pair<String, String>>>> = listOf(
    "Comment Po travaille" to listOf(
        "Façon de travailler" to "Demande avant les actions sensibles",
        "Réflexion" to "Moyenne",
        "Méthode" to "Automatique (liste d'étapes, relecture)",
        "Ce que je vois pendant le travail" to "L'essentiel",
        "Montrer le raisonnement" to "Replié",
    ),
    "Modèles" to listOf(
        "Modèle" to "Choisi automatiquement",
        "Moteurs du PC" to "Strata · llama.cpp",
        "Modèle d'appoint (2e carte)" to "Aucun",
        "Mémoire de la conversation" to "Résumer quand elle est pleine",
    ),
    "Assistants" to listOf(
        "Confier du travail aux assistants" to "Oui",
        "En même temps" to "Automatique",
        "Profils" to "6 profils",
    ),
    "Outils et connexions" to listOf(
        "Serveurs d'outils (MCP)" to "2 branchés",
        "Compétences" to "11",
        "Recherche sur le web" to "Activée",
        "Toujours autoriser / toujours refuser" to "3 règles",
    ),
    "Mémoire de Po" to listOf("Ce que Po retient" to "14 souvenirs"),
    "Po Labs" to listOf("Po Labs" to "Activé", "Commencer après" to "30 min d'inactivité", "Partager avec la communauté" to "2 contributions"),
    "Voix" to listOf("Dictée (sur le PC)" to "Désactivée", "Lire les réponses à voix haute" to "Au toucher"),
    "Appareils" to listOf("PC liés" to "PC-BUREAU", "Compte GitHub" to "ton-compte"),
    "Apparence" to listOf("Thème" to "Po", "Clair ou sombre" to "Comme le téléphone", "Langue" to "Français", "Vibrations" to "Activées"),
    "Avancé" to listOf("Toutes les commandes" to "54", "Ce que Po dit au modèle" to "Visible", "Accrocs repérés" to "2 réparations proposées", "Pilotage externe (MCP)" to "Désactivé"),
)

@Composable
fun SettingsList(p: Palette, modifier: Modifier = Modifier, contentPadding: PaddingValues = PaddingValues(16.dp)) {
    LazyColumn(modifier, contentPadding = contentPadding, verticalArrangement = Arrangement.spacedBy(4.dp)) {
        SETTINGS.forEach { (group, rows) ->
            item { Text(group, color = p.accent2, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 18.dp, bottom = 6.dp, start = 4.dp)) }
            item {
                Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(p.radius)).background(p.surface)) {
                    rows.forEachIndexed { i, (label, value) ->
                        Row(Modifier.fillMaxWidth().clickable {}.padding(horizontal = 16.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                            Text(label, color = p.text, fontSize = 15.sp, modifier = Modifier.weight(1f))
                            Text(value, color = p.dim, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(start = 12.dp))
                        }
                        if (i < rows.lastIndex) Box(Modifier.fillMaxWidth().padding(start = 16.dp).height(1.dp).background(p.line))
                    }
                }
            }
        }
        item { Spacer(Modifier.height(80.dp)) }
    }
}
