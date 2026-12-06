package dev.po.remote.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import dev.po.remote.Screen

/**
 * The first start: the engines Po found (and those it can install), the models with how each
 * would run here (and those worth downloading), the settings (Po's recommended ones unless the
 * user changes them), then the projects. Every step can be passed; it opens again from Settings.
 */
@Composable
internal fun WelcomeScreen(state: AppState) {
    val pc = state.hardwarePc ?: state.pcs.firstOrNull { it.reachable }?.id
    var step by remember { mutableIntStateOf(0) }
    var chosen by remember { mutableStateOf<String?>(null) }
    val finish: () -> Unit = { state.welcomeDone(); state.back() }
    BackHandler { if (step > 0) step -= 1 else finish() }
    LaunchedEffect(pc) {
        if (pc != null) {
            state.loadEngines(pc)
            state.loadModelChoices(pc)
        }
    }
    val titles = listOf(R.string.wl_engines, R.string.wl_models, R.string.wl_settings, R.string.wl_ready)
    Ground {
        Box(Modifier.fillMaxSize()) {
            DotSky()
            Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
                PageTop(stringResource(R.string.wl_title), onBack = { if (step > 0) step -= 1 else finish() }, menu = false) {
                    TextButton(onClick = finish) { Text(stringResource(R.string.wl_skip)) }
                }
                // Where the user is: four steps, the current one lit.
                Row(Modifier.padding(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    titles.forEachIndexed { i, _ ->
                        Box(
                            Modifier.weight(1f).height(4.dp).clip(RoundedCornerShape(2.dp))
                                .background(if (i <= step) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHighest),
                        )
                    }
                }
                Text(
                    stringResource(titles[step]), style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 4.dp),
                )
                Column(
                    Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    if (pc == null) {
                        Box(Modifier.fillMaxWidth().height(160.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp) }
                        return@Column
                    }
                    when (step) {
                        0 -> {
                            Text(stringResource(R.string.wl_engines_text), fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            EngineSummaries(state, pc)
                        }
                        1 -> {
                            Text(stringResource(R.string.wl_models_text), fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            val list = state.modelChoices
                            if (list == null) {
                                Box(Modifier.fillMaxWidth().height(120.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp) }
                            } else {
                                list.forEach { m ->
                                    ModelChoiceCard(m, onOptimize = { state.go(Screen.Optimize(pc, m.id, m.label)) }, kept = { done -> state.optimizeSaved(pc, m.id, done) }, onFavorite = { on -> state.setFavorite(pc, m.id, on) }) {
                                        chosen = m.id
                                        state.loadModel(pc, m.id)
                                        step = 2
                                    }
                                }
                                ModelOffers(state, pc)
                            }
                        }
                        2 -> {
                            Text(stringResource(R.string.wl_settings_text), fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            chosen?.let { id ->
                                val m = state.modelChoices?.firstOrNull { it.id == id }
                                if (m != null) {
                                    var tuning by remember { mutableStateOf(false) }
                                    ActionPill(stringResource(R.string.wl_settings_open, m.label)) { tuning = true }
                                    if (tuning) ModelSettingsSheet(state, pc, m.id, m.label, m.engine) { tuning = false }
                                }
                            }
                        }
                        else -> {
                            Text(stringResource(R.string.wl_ready_text), fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            ActionPill(stringResource(R.string.wl_to_projects), on = true) {
                                state.welcomeDone()
                                state.back()
                                state.go(Screen.Projects)
                            }
                        }
                    }
                    Spacer(Modifier.height(24.dp))
                }
                Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (step > 0) TextButton(onClick = { step -= 1 }) { Text(stringResource(R.string.wl_previous)) }
                    Spacer(Modifier.weight(1f))
                    if (step < titles.size - 1) ActionPill(stringResource(R.string.wl_next), on = true) { step += 1 }
                    else ActionPill(stringResource(R.string.wl_finish), on = true) { finish() }
                }
            }
        }
    }
}
