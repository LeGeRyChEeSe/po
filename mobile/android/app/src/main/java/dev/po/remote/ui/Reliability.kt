package dev.po.remote.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.ReliabilityRec

/** A score's colour: good, fair, poor. */
@Composable
private fun scoreColor(score: Int): Color = when {
    score >= 80 -> MaterialTheme.colorScheme.primary
    score >= 60 -> MaterialTheme.colorScheme.tertiary
    else -> MaterialTheme.colorScheme.error
}

/** How sure a score is, in one sign: ○ little seen, ◐ some, ● much. */
private fun sureSign(confidence: String) = when (confidence) {
    "high" -> "●"
    "medium" -> "◐"
    else -> "○"
}

@Composable
private fun sureLabel(confidence: String) = stringResource(
    when (confidence) {
        "high" -> R.string.sc_conf_high
        "medium" -> R.string.sc_conf_medium
        else -> R.string.sc_conf_low
    },
)

/**
 * The reliability tab: how each model did per kind of task on this PC (its tasks done, its tool
 * calls without an error of its own, the replays where its result was kept). An overview table
 * of every model and role, and for one role the models ranked, a bar and a curve each.
 */
@Composable
internal fun ReliabilityTab(state: AppState, pc: String) {
    LaunchedEffect(pc) { state.loadReliability(pc) }
    val book = state.reliability
    if (book == null) {
        Box(Modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        return
    }
    if (book.entries.isEmpty()) {
        Text(stringResource(R.string.sc_empty), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    val seen = book.roles.filter { role -> book.entries.any { it.role == role } }
    var role by remember { mutableStateOf<String?>(null) }
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FilterChip(selected = role == null, onClick = { role = null }, label = { Text(stringResource(R.string.sc_overview)) })
        seen.forEach { r -> FilterChip(selected = role == r, onClick = { role = r }, label = { Text(roleLabel(r)) }) }
    }
    when (val chosen = role) {
        null -> Overview(book.entries, seen) { role = it }
        else -> Ranking(book.entries.filter { it.role == chosen })
    }
    Text(stringResource(R.string.sc_formula), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** Every model in every role seen: a table, a coloured score per cell; a column's head opens its ranking. */
@Composable
private fun Overview(entries: List<ReliabilityRec>, roles: List<String>, open: (String) -> Unit) {
    val models = entries.groupBy { it.model }.entries.sortedByDescending { (_, list) -> list.maxOf { it.score } }
    Card(Modifier.fillMaxWidth()) {
        Row(Modifier.padding(12.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(stringResource(R.string.sc_model), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.height(28.dp))
                models.forEach { (model, _) ->
                    Box(Modifier.height(28.dp).width(150.dp), contentAlignment = Alignment.CenterStart) {
                        Text(model, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                roles.forEach { r ->
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Box(Modifier.height(28.dp).clip(RoundedCornerShape(6.dp)).clickable { open(r) }.padding(horizontal = 4.dp), contentAlignment = Alignment.Center) {
                            Text(roleLabel(r), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                        }
                        models.forEach { (_, list) ->
                            val e = list.firstOrNull { it.role == r }
                            Box(Modifier.height(28.dp).width(64.dp), contentAlignment = Alignment.Center) {
                                if (e == null) {
                                    Text("·", color = MaterialTheme.colorScheme.outline)
                                } else {
                                    val color = scoreColor(e.score.toInt())
                                    Box(
                                        Modifier.clip(RoundedCornerShape(8.dp)).background(color.copy(alpha = if (e.confidence == "low") 0.12f else 0.24f)).padding(horizontal = 8.dp, vertical = 3.dp),
                                    ) {
                                        Text("${e.score} ${sureSign(e.confidence)}", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, color = color)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Text(stringResource(R.string.sc_legend), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** One role: the models best first, each with its score as a bar, its latest tasks as a curve, and what the score rests on. */
@Composable
private fun Ranking(entries: List<ReliabilityRec>) {
    entries.forEachIndexed { i, e ->
        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("${i + 1}", style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.width(24.dp))
                    Text(e.model, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    Text("${e.score}", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = scoreColor(e.score.toInt()))
                }
                ScoreBar(e.score.toInt())
                if (e.recent.size >= 2) Trend(e.recent)
                val parts = buildList {
                    add(stringResource(R.string.sc_runs, e.completed.toInt(), e.runs.toInt()))
                    if (e.calls > 0uL) add(stringResource(R.string.sc_calls, e.faults.toInt(), e.calls.toInt()))
                    if (e.wins + e.losses > 0uL) add(stringResource(R.string.sc_votes, e.wins.toInt(), e.losses.toInt()))
                    add("${sureSign(e.confidence)} ${sureLabel(e.confidence)}")
                }
                Text(parts.joinToString(" · "), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

/** A score out of 100, as a bar. */
@Composable
private fun ScoreBar(score: Int) {
    val color = scoreColor(score)
    val track = MaterialTheme.colorScheme.surfaceVariant
    Canvas(Modifier.fillMaxWidth().height(10.dp)) {
        val radius = CornerRadius(size.height / 2, size.height / 2)
        drawRoundRect(track, cornerRadius = radius)
        drawRoundRect(color, size = Size(size.width * score.coerceIn(0, 100) / 100f, size.height), cornerRadius = radius)
    }
}

/** The latest tasks: the share done over a sliding window of five, as a curve, a dot per task below. */
@Composable
private fun Trend(recent: List<Boolean>) {
    val window = minOf(5, recent.size)
    val points = recent.windowed(window).map { w -> w.count { it }.toFloat() / w.size }
    val line = MaterialTheme.colorScheme.primary
    val good = MaterialTheme.colorScheme.primary
    val bad = MaterialTheme.colorScheme.error
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(R.string.sc_trend), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Canvas(Modifier.fillMaxWidth().height(36.dp)) {
            if (points.size >= 2) {
                val step = size.width / (points.size - 1)
                for (k in 1 until points.size) {
                    drawLine(
                        line,
                        Offset(step * (k - 1), size.height * (1 - points[k - 1])),
                        Offset(step * k, size.height * (1 - points[k])),
                        strokeWidth = 3.dp.toPx(),
                        cap = StrokeCap.Round,
                    )
                }
            } else {
                drawLine(line, Offset(0f, size.height * (1 - points[0])), Offset(size.width, size.height * (1 - points[0])), strokeWidth = 3.dp.toPx())
            }
        }
        Canvas(Modifier.fillMaxWidth().height(6.dp)) {
            val step = size.width / recent.size
            recent.forEachIndexed { k, ok ->
                drawCircle(if (ok) good else bad, radius = minOf(step, size.height) / 2.5f, center = Offset(step * k + step / 2, size.height / 2))
            }
        }
    }
}
