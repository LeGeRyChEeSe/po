package dev.po.remote.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R

/**
 * The PC's engines in one block: each with its colour, its version, whether it serves now (and
 * what), how many models it can run. The two Po drives itself say so.
 */
@Composable
internal fun EnginesBlock(state: AppState, pc: String?) {
    LaunchedEffect(pc) { pc?.let { state.loadEngines(it) } }
    val engines = state.engines ?: return
    Column {
        Overline(stringResource(R.string.en_title), modifier = Modifier.padding(bottom = 6.dp))
        Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh)) {
            if (engines.isEmpty()) Text(stringResource(R.string.en_none), Modifier.padding(16.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
            engines.forEach { e ->
                Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                    val serving = e.ports.isNotEmpty()
                    if (serving) LiveDot(engineColor(e.kind), 10.dp)
                    else androidx.compose.foundation.layout.Box(Modifier.size(10.dp).clip(CircleShape).background(engineColor(e.kind).copy(alpha = 0.45f)))
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(e.name, fontWeight = FontWeight.SemiBold)
                            e.version?.let {
                                Spacer(Modifier.width(6.dp))
                                Text(it.substringBefore(" ("), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                        val what = buildList {
                            if (serving) add(stringResource(R.string.en_serving) + e.loaded.firstOrNull()?.let { " $it" }.orEmpty()) else add(stringResource(R.string.en_installed))
                            if (e.models.isNotEmpty()) add(pluralStringResource(R.plurals.en_models, e.models.size, e.models.size))
                        }
                        Text(what.joinToString(" · "), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        // The stable release checked with this Po, when another is installed (a nightly).
                        val certified = e.certified
                        if (certified != null && !e.certifiedOk) {
                            Text(stringResource(R.string.en_certified, certified), fontSize = 12.sp, color = LocalPo.current.warn)
                        }
                        // A newer stable release, not checked with this Po yet.
                        val latest = e.latest
                        if (latest != null && latest != certified) {
                            Text(stringResource(R.string.en_latest, latest), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        // What the engine itself recommends to run.
                        e.suggested.take(3).forEach { s ->
                            Text(s, fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    if (e.recommended) Text(stringResource(R.string.en_recommended), fontSize = 11.sp, color = LocalPo.current.ok, fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
}
