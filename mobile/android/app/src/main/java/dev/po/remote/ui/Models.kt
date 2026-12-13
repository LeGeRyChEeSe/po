package dev.po.remote.ui

import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.Icons
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.TextButton
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.LoadProgressRec
import uniffi.po_mobile.LoadedModelRec
import uniffi.po_mobile.ModelChoiceRec
import kotlinx.coroutines.delay
import androidx.compose.runtime.mutableIntStateOf
import uniffi.po_mobile.LoadingRec
import androidx.compose.ui.text.style.TextOverflow

/** "131072" is "131k", "262144" is "262k". */
internal fun contextText(tokens: UInt): String = when {
    tokens == 0u -> ""
    tokens >= 1_000_000u -> "${tokens.toLong() / 1_000_000}M"
    else -> "${tokens.toLong() / 1000}k"
}

/** "72326" MiB is "70.6 GB"; under a gigabyte, in MB. */
internal fun sizeText(mib: ULong): String = if (mib >= 1024u) "%.1f GB".format(mib.toLong() / 1024f) else "$mib MB"

/** One fact about a model, in a small pill that never cuts its text. */
@Composable
private fun Fact(text: String, color: Color = MaterialTheme.colorScheme.onSurfaceVariant, mono: Boolean = false, bold: Boolean = false) {
    Text(
        text,
        Modifier.clip(RoundedCornerShape(8.dp)).background(color.copy(alpha = 0.12f)).padding(horizontal = 8.dp, vertical = 3.dp),
        fontSize = 12.sp, color = color, fontFamily = if (mono) FontFamily.Monospace else null,
        fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal,
    )
}

/**
 * Everything about a model the choice depends on, wrapped on as many lines as it takes: its
 * engine, its quantization, who made it, its size, its context. Nothing is ever cut.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ModelFacts(engine: String, quant: String?, origin: String?, params: String?, context: UInt, sizeMib: ULong?, variant: String?) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(
            Modifier.clip(RoundedCornerShape(8.dp)).background(engineColor(engine).copy(alpha = 0.16f)).padding(horizontal = 8.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.size(7.dp).clip(CircleShape).background(engineColor(engine)))
            Spacer(Modifier.width(5.dp))
            Text(engineName(engine), fontSize = 12.sp, color = engineColor(engine), fontWeight = FontWeight.SemiBold)
        }
        quant?.let { Fact(it, MaterialTheme.colorScheme.primary, mono = true, bold = true) }
        variant?.split(" · ")?.forEach { Fact(it) }
        origin?.let { Fact(stringResource(R.string.md_by, it)) }
        params?.let { Fact(stringResource(R.string.md_params, it)) }
        if (context > 0u) Fact(stringResource(R.string.md_context, contextText(context)))
        sizeMib?.takeIf { it > 0u }?.let { Fact(sizeText(it)) }
    }
}

/** A model the PC can start, as the choice shows it: its whole name, then its facts.
 * A touch on the card opens its details; it starts only by its own button ([onLaunch], named
 * [launchLabel]), never by a touch anywhere on it. [onFavorite] puts its star. */
@Composable
internal fun ModelChoiceCard(
    m: ModelChoiceRec,
    onOptimize: (() -> Unit)? = null,
    kept: ((((uniffi.po_mobile.OptimizeRec?) -> Unit)) -> Unit)? = null,
    onSettings: (() -> Unit)? = null,
    onFavorite: ((Boolean) -> Unit)? = null,
    launchLabel: String? = null,
    // Nothing left to do with it: loaded, or for a session, the model it uses already.
    inUse: Boolean = m.loaded,
    onLaunch: (() -> Unit)? = null,
) {
    var details by remember { mutableStateOf(false) }
    if (details) ModelDetails(m, onOptimize?.let { go -> { details = false; go() } }, kept) { details = false }
    val edge = when {
        m.loaded -> LocalPo.current.ok
        m.favorite -> LocalPo.current.link
        m.default -> MaterialTheme.colorScheme.primary
        else -> engineColor(m.engine)
    }
    CutCard(edge, onClick = { details = true }) {
        Row(verticalAlignment = Alignment.Top) {
            Text(m.label, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            if (m.default && !m.loaded) Text(stringResource(R.string.md_default), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold)
            // A favourite: first on the page, one touch from the cockpit.
            if (onFavorite != null) Icon(
                if (m.favorite) PoIcons.Star else PoIcons.StarOutline,
                stringResource(if (m.favorite) R.string.ml_fav_remove else R.string.ml_fav_add),
                Modifier.padding(start = 8.dp).size(22.dp).clip(CircleShape).clickable { onFavorite(!m.favorite) },
                tint = if (m.favorite) LocalPo.current.link else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            // Its own settings (context, cache, cards, reasoning...), kept on the PC for its loads.
            if (onSettings != null) Icon(
                PoIcons.Tune, stringResource(R.string.model_settings),
                Modifier.padding(start = 8.dp).size(20.dp).clip(CircleShape).clickable { onSettings() },
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            // Its whole card: every detail Po has of it, measured or estimated.
            Icon(
                Icons.Outlined.Info, stringResource(R.string.md_details),
                Modifier.padding(start = 8.dp).size(20.dp).clip(CircleShape).clickable { details = true },
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        ModelFacts(m.engine, m.quant, m.origin, m.params, m.context, m.sizeMib, m.variant)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) { ModelSpeed(m) }
            if (m.loaded) Text(stringResource(R.string.ml_in_memory), fontSize = 13.sp, color = LocalPo.current.ok, fontWeight = FontWeight.SemiBold)
            when {
                inUse -> {}
                onLaunch != null -> LaunchButton(launchLabel ?: stringResource(R.string.ml_launch), onLaunch)
            }
        }
    }
}

/** The one way a model starts: a button of its own. */
@Composable
internal fun LaunchButton(text: String, onClick: () -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(18.dp)).background(MaterialTheme.colorScheme.primary).clickable(onClick = onClick).padding(start = 10.dp, end = 14.dp, top = 7.dp, bottom = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(PoIcons.Play, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onPrimary)
        Spacer(Modifier.width(4.dp))
        Text(text, color = MaterialTheme.colorScheme.onPrimary, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}

/** How fast it runs here: measured first, then what its optimization measured, else where it would run. */
@Composable
private fun ModelSpeed(m: ModelChoiceRec) {
    val writing = m.measuredWriting
    if (writing != null) {
        Text(
            listOfNotNull(
                stringResource(R.string.md_measured_writing, writing.toInt()),
                m.measuredReading?.let { stringResource(R.string.md_measured_reading, it.toInt()) },
            ).joinToString(" · "),
            fontSize = 12.sp, color = LocalPo.current.ok, fontWeight = FontWeight.SemiBold,
        )
    } else if (m.optimizedWriting != null) {
        Text(stringResource(R.string.md_optimized_writing, m.optimizedWriting!!.toInt()), fontSize = 12.sp, color = LocalPo.current.ok, fontWeight = FontWeight.SemiBold)
    } else when (m.fit) {
        "vram" -> Text(stringResource(R.string.md_fit_vram), fontSize = 12.sp, color = LocalPo.current.ok)
        "vram_split" -> Text(stringResource(R.string.md_fit_split), fontSize = 12.sp, color = LocalPo.current.ok)
        "vram_ram" -> Text(stringResource(R.string.md_fit_ram), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        "too_big" -> Text(stringResource(R.string.md_too_big), fontSize = 12.sp, color = LocalPo.current.broken)
        else -> if (m.fits == false) Text(stringResource(R.string.md_too_big), fontSize = 12.sp, color = LocalPo.current.broken)
    }
}

/**
 * The confirmation before a model starts. Nothing loaded: start it. Another model running: start
 * it as well (offered only when both fit in the cards' free memory), or stop the other first -
 * said when the other is answering. A model Po thinks too big is said too.
 */
@Composable
internal fun LaunchAsk(state: AppState, pc: String, asked: ModelChoiceRec, loadId: String? = null, title: String? = null, onClose: () -> Unit) {
    // What runs now and the cards' memory free now, asked again: a list read before another
    // model started would offer the wrong choices.
    var fresh by remember(asked.id) { mutableStateOf(false) }
    LaunchedEffect(asked.id) {
        state.refreshUsage(pc)
        state.loadModelChoices(pc) { fresh = true }
    }
    if (!fresh) {
        AlertDialog(
            onDismissRequest = onClose,
            title = { Text(stringResource(R.string.ml_title, title ?: asked.label)) },
            text = { Box(Modifier.fillMaxWidth().height(60.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp) } },
            confirmButton = {},
            dismissButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.cancel)) } },
        )
        return
    }
    val m = state.modelChoices?.firstOrNull { it.id == asked.id } ?: asked
    val others = state.usage?.models.orEmpty().filter { it.id != m.id }
    val stoppable = others.filter { it.unloadable }
    val tooBig = m.fit == "too_big" || m.fits == false
    // A pack starts by its default model (`m`), asked by the pack's own name.
    val go = { mode: String? -> onClose(); state.loadModelAs(pc, loadId ?: m.id, mode) }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(stringResource(R.string.ml_title, title ?: m.label)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (others.isEmpty()) Text(stringResource(R.string.ml_text), fontSize = 14.sp)
                else {
                    Text(stringResource(R.string.ml_running, others.joinToString(", ") { it.label.ifBlank { it.id } }), fontSize = 14.sp)
                    Text(stringResource(if (m.fitsBeside) (if (others.size > 1) R.string.ml_beside_hint_many else R.string.ml_beside_hint) else if (others.size > 1) R.string.ml_no_room_many else R.string.ml_no_room), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (stoppable.any { it.busy }) Text(stringResource(R.string.ml_running_busy), fontSize = 13.sp, color = LocalPo.current.warn)
                }
                if (tooBig) Text(stringResource(R.string.md_risky_text, m.label), fontSize = 13.sp, color = LocalPo.current.warn)
                // The choices, one under the other: each says what it does.
                Column(Modifier.fillMaxWidth().padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(8.dp), horizontalAlignment = Alignment.End) {
                    when {
                        others.isEmpty() -> LaunchButton(stringResource(if (tooBig) R.string.md_risky_go else R.string.ml_go)) { go(null) }
                        else -> {
                            if (m.fitsBeside) LaunchButton(stringResource(R.string.ml_beside)) { go("beside") }
                            if (stoppable.isNotEmpty()) LaunchButton(stringResource(if (stoppable.size > 1) R.string.ml_replace_many else R.string.ml_replace)) { go("replace") }
                            // Neither possible (a server Po cannot stop): started as Po always did.
                            if (!m.fitsBeside && stoppable.isEmpty()) LaunchButton(stringResource(R.string.ml_go)) { go(null) }
                        }
                    }
                }
            }
        },
        confirmButton = {},
        dismissButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.cancel)) } },
    )
}

/**
 * The choice of a model: every model of the PC, all engines together, described in full, with a
 * search and a sort as on the models page; the PC's packs first, chosen as a model is. [onPick]
 * gets the model touched (a session switches to it, the cockpit loads it), [onPack] the pack (the
 * cockpit starts it itself).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ModelsSheet(
    state: AppState,
    pc: String,
    title: String,
    launching: Boolean = false,
    onPack: ((uniffi.po_mobile.PackRec) -> Unit)? = null,
    onPick: (ModelChoiceRec) -> Unit,
    onClose: () -> Unit,
) {
    LaunchedEffect(pc) { state.loadModelChoices(pc); state.loadPacks(pc) }
    var query by remember { mutableStateOf("") }
    var askingPack by remember { mutableStateOf<uniffi.po_mobile.PackRec?>(null) }
    askingPack?.let { p -> PackLaunch(state, pc, p) { askingPack = null; onClose() } }
    // Started on the PC (the cockpit): confirmed first, beside or instead of what runs.
    var asking by remember { mutableStateOf<ModelChoiceRec?>(null) }
    asking?.let { m -> LaunchAsk(state, pc, m) { asking = null; onClose() } }
    // A model Po thinks too big is loaded only once the user knows what may happen.
    var risky by remember { mutableStateOf<ModelChoiceRec?>(null) }
    risky?.let { m ->
        AlertDialog(
            onDismissRequest = { risky = null },
            title = { Text(stringResource(R.string.md_risky_title)) },
            text = { Text(stringResource(R.string.md_risky_text, m.label)) },
            confirmButton = { TextButton(onClick = { risky = null; onPick(m) }) { Text(stringResource(R.string.md_risky_go)) } },
            dismissButton = { TextButton(onClick = { risky = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 16.dp)) {
            Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(start = 4.dp, bottom = 12.dp))
            SearchAndSort(state, query) { query = it }
            val q = query.trim()
            // Sorted as asked, the favourites first all the same; what the search names only.
            val list = state.modelChoices?.let { all -> ModelSort.sorted(all.filter { ModelSort.matches(it, q) }, state.modelSort, state.modelSortDesc).sortedByDescending { it.favorite } }
            val packs = if (launching || onPack != null) state.packs?.packs.orEmpty().filter { packMatches(it, q) } else emptyList()
            val activePack = if (launching) state.usage?.packId else state.status?.pack
            // The packs come first: shown before them, the list kept its place and hid them above it.
            if (list == null || (state.packs == null && (launching || onPack != null))) {
                Box(Modifier.fillMaxWidth().height(160.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.dp) }
            } else {
                LazyColumn(Modifier.heightIn(max = 620.dp).padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    if (packs.isNotEmpty()) {
                        item { Overline(stringResource(R.string.pk_section)) }
                        items(packs, key = { "pack:" + it.id }) { p ->
                            PackLaunchCard(p, current = activePack == p.id, launchLabel = stringResource(if (launching) R.string.ml_launch else R.string.ml_use)) {
                                if (launching) askingPack = p else onPack?.invoke(p)
                            }
                        }
                        item { Overline(stringResource(R.string.ml_on_pc) + " (${list.size})", modifier = Modifier.padding(top = 4.dp)) }
                    }
                    if (list.isEmpty() && q.isNotEmpty()) item { Text(stringResource(R.string.ml_on_pc_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                    items(list, key = { it.id }) { m ->
                        val optimize = { onClose(); state.go(dev.po.remote.Screen.Optimize(pc, m.id, m.label)) }
                        ModelChoiceCard(
                            m, onOptimize = optimize, kept = { done -> state.optimizeSaved(pc, m.id, done) },
                            onFavorite = { on -> state.setFavorite(pc, m.id, on) },
                            launchLabel = stringResource(if (launching) R.string.ml_launch else R.string.ml_use),
                            // One loaded for another session, or started from the cockpit, can be taken by this one.
                            inUse = m.loaded && (launching || state.status?.model == m.id),
                        ) {
                            when {
                                launching -> asking = m
                                !m.loaded && (m.fit == "too_big" || m.fits == false) -> risky = m
                                else -> onPick(m)
                            }
                        }
                    }
                    if (q.isEmpty()) item { ModelOffers(state, pc) }
                    item { Spacer(Modifier.height(16.dp)) }
                }
            }
        }
    }
}

/** A model in memory on the PC: its whole name, its facts, whether it works now. */
@Composable
internal fun LoadedModelLine(m: LoadedModelRec, tokS: Int = 0) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (m.busy) LiveDot(MaterialTheme.colorScheme.primary, 10.dp) else Box(Modifier.size(10.dp).clip(CircleShape).background(LocalPo.current.ok))
            Spacer(Modifier.width(10.dp))
            Text(m.label.ifBlank { m.id }, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        }
        Text(
            // While it writes: how fast, live - the one figure that matters then.
            stringResource(if (m.busy) R.string.md_working else R.string.md_ready) + " · " +
                if (m.busy && tokS > 0) "$tokS tok/s" else stringResource(R.string.md_port, m.port.toInt()),
            fontSize = 12.sp, color = if (m.busy) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        ModelFacts(m.engine, m.quant, null, null, m.context, null, null)
    }
}

/** "65" seconds is "1:05". */
private fun clock(ms: Long): String {
    val s = (ms / 1000).coerceAtLeast(0)
    return "%d:%02d".format(s / 60, s % 60)
}

/**
 * A model loading: a ring that fills with the real time against the time it took last time (or
 * turns on itself when Po does not know), the engine's own stage, and the clock.
 */
@Composable
internal fun LoadingRing(load: LoadProgressRec) {
    val expected = load.expectedMs?.toLong()
    val elapsed = load.elapsedMs.toLong()
    val target = if (expected != null && expected > 0) (elapsed.toFloat() / expected).coerceIn(0f, 0.97f) else null
    val shown by animateFloatAsState(target ?: 0f, tween(900, easing = LinearEasing), label = "load")
    val spin by rememberInfiniteTransition(label = "spin").animateFloat(0f, 360f, infiniteRepeatable(tween(1600, easing = LinearEasing), RepeatMode.Restart), label = "a")
    val color = MaterialTheme.colorScheme.primary
    val track = MaterialTheme.colorScheme.surfaceContainerHighest
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(contentAlignment = Alignment.Center) {
            Canvas(Modifier.size(64.dp)) {
                val stroke = 6.dp.toPx()
                val inset = stroke / 2
                val box = Size(size.width - stroke, size.height - stroke)
                drawArc(track, 0f, 360f, false, Offset(inset, inset), box, style = Stroke(stroke))
                if (target != null) drawArc(color, -90f, 360f * shown, false, Offset(inset, inset), box, style = Stroke(stroke, cap = StrokeCap.Round))
                else drawArc(color, spin - 90f, 70f, false, Offset(inset, inset), box, style = Stroke(stroke, cap = StrokeCap.Round))
            }
            Text(clock(elapsed), fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        }
        Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f)) {
            Text(load.label.ifBlank { load.model }, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            if (load.stage.isNotBlank()) Text(load.stage, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (expected != null && expected > elapsed) {
                Text(stringResource(R.string.md_left, clock(expected - elapsed)), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary)
            }
        }
    }
}

@Composable
private fun EngineActivityLine(activity: LoadingRec) {
    var seconds by remember(activity.sinceMs) { mutableIntStateOf(0) }
    LaunchedEffect(activity.sinceMs) {
        while (true) {
            seconds = ((System.currentTimeMillis() - activity.sinceMs.toLong()) / 1000).toInt().coerceAtLeast(0)
            delay(1000)
        }
    }
    Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Tone.Running.color())
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(
                stringResource(if (activity.stopping) R.string.stopping_model else R.string.loading_model) + " " + activity.model,
                fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis,
            )
            Text(
                listOf(activity.stage, stringResource(R.string.loading_seconds, seconds)).filter { it.isNotBlank() }.joinToString(" · "),
                fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/**
 * The cockpit's model card: the model at work with its facts and a way to change it; a load under
 * way with its ring; or nothing in memory and the default model one touch away.
 */
@Composable
internal fun CockpitModelCard(state: AppState, pc: String) {
    var choosing by remember { mutableStateOf(false) }
    var stopping by remember { mutableStateOf(false) }
    // A favourite started from the cockpit, confirmed first.
    var quick by remember { mutableStateOf<ModelChoiceRec?>(null) }
    // The models are asked once: the start button then names the default one.
    LaunchedEffect(pc) { if (state.modelChoices == null) state.loadModelChoices(pc) }
    val usage = state.usage
    val load = usage?.load
    val loaded = usage?.models.orEmpty()
    val loading = load != null && !load.done && load.error == null
    // A model started or stopped by anyone on the PC (a session, a pack, a script): said here,
    // without opening anything.
    val engines = usage?.engines.takeIf { !loading }
    CutCard(if (loading || engines != null) MaterialTheme.colorScheme.primary else if (loaded.isNotEmpty()) LocalPo.current.ok else MaterialTheme.colorScheme.outline) {
        Overline(stringResource(R.string.md_model))
        // The pack started as a model is: the new conversations work with it.
        usage?.packName?.let { name ->
            Text(stringResource(R.string.pk_active_line, name), fontSize = 13.sp, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold)
        }
        when {
            loading -> LoadingRing(load!!)
            engines != null -> EngineActivityLine(engines)
            loaded.isNotEmpty() -> {
                // How fast the model writes, from the sessions at work (refreshed with the cockpit).
                val tokS = state.allSessions.filter { it.busy }.maxOfOrNull { it.tokS.toInt() } ?: 0
                loaded.forEach { LoadedModelLine(it, if (it.busy) tokS else 0) }
            }
            else -> {
                val label = state.defaultModelLabel
                Box(
                    Modifier.fillMaxWidth().padding(top = 4.dp).heightIn(min = 52.dp).clip(RoundedCornerShape(26.dp))
                        .background(MaterialTheme.colorScheme.primary).clickable {
                            // Confirmed as every start is (the default model known once listed).
                            val default = state.modelChoices?.firstOrNull { it.default }
                            if (default != null) quick = default else state.loadModel(pc, null)
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        if (label != null) stringResource(R.string.md_launch, label) else stringResource(R.string.md_launch_default),
                        color = MaterialTheme.colorScheme.onPrimary, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 18.dp, vertical = 12.dp),
                    )
                }
            }
        }
        load?.error?.let { Text(it, fontSize = 13.sp, color = MaterialTheme.colorScheme.error) }
        // The favourites, one touch each (then confirmed): those not in memory already.
        val favorites = state.modelChoices.orEmpty().filter { it.favorite && !it.loaded }
        if (!loading && favorites.isNotEmpty()) FavoriteChips(favorites) { quick = it }
        if (!loading) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    stringResource(R.string.md_change),
                    Modifier.clip(RoundedCornerShape(10.dp)).border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(10.dp)).clickable { choosing = true }.padding(horizontal = 12.dp, vertical = 8.dp),
                    fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
                )
                // Stopping it, one touch away: the card's memory back (a model writing is asked first).
                val stoppable = loaded.filter { it.unloadable }
                if (stoppable.isNotEmpty()) {
                    Text(
                        stringResource(R.string.md_stop),
                        Modifier.clip(RoundedCornerShape(10.dp)).border(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.6f), RoundedCornerShape(10.dp))
                            .clickable { if (stoppable.any { it.busy }) stopping = true else stoppable.forEach { state.unloadLoaded(pc, it) } }
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        fontSize = 13.sp, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        }
    }
    if (choosing) ModelsSheet(state, pc, stringResource(R.string.md_choose), launching = true, onPick = { choosing = false }) { choosing = false }
    quick?.let { m -> LaunchAsk(state, pc, m) { quick = null } }
    if (stopping) AlertDialog(
        onDismissRequest = { stopping = false },
        title = { Text(stringResource(R.string.md_stop_busy_title)) },
        text = { Text(stringResource(R.string.md_stop_busy_text)) },
        confirmButton = { TextButton(onClick = { stopping = false; loaded.filter { it.unloadable }.forEach { state.unloadLoaded(pc, it) } }) { Text(stringResource(R.string.md_stop), color = MaterialTheme.colorScheme.error) } },
        dismissButton = { TextButton(onClick = { stopping = false }) { Text(stringResource(R.string.cancel)) } },
    )
}

/** The favourites as small buttons, each starting its model (after the confirmation). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun FavoriteChips(favorites: List<ModelChoiceRec>, onLaunch: (ModelChoiceRec) -> Unit) {
    Overline(stringResource(R.string.ml_quick), modifier = Modifier.padding(top = 4.dp))
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        favorites.forEach { m ->
            Row(
                Modifier.clip(RoundedCornerShape(16.dp)).border(1.dp, LocalPo.current.warn.copy(alpha = 0.6f), RoundedCornerShape(16.dp))
                    .clickable { onLaunch(m) }.padding(start = 8.dp, end = 12.dp, top = 7.dp, bottom = 7.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(PoIcons.Play, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.width(4.dp))
                Text(m.label, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
                m.quant?.let { Text(" · $it", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, fontFamily = FontFamily.Monospace) }
            }
        }
    }
}

/**
 * The models Po recommends for this PC and is not holding yet: each with the quantization advised
 * here, its size and how it would run; a touch downloads it on the PC (checked, resumable), the
 * download followed as it goes.
 */
@Composable
internal fun ModelOffers(state: AppState, pc: String, withSearch: Boolean = true) {
    var offers by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<List<uniffi.po_mobile.ModelOfferRec>?>(null) }
    var task by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<uniffi.po_mobile.EngineTaskRec?>(null) }
    var following by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    var asking by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<uniffi.po_mobile.ModelOfferRec?>(null) }
    LaunchedEffect(pc) {
        state.modelOffers(pc) { offers = it }
        state.engineTask(pc, "model") { t -> task = t; following = t != null && t.stage != "done" && t.stage != "failed" }
    }
    LaunchedEffect(following) {
        while (following) {
            kotlinx.coroutines.delay(1000)
            state.engineTask(pc, "model") { t ->
                task = t
                if (t == null || t.stage == "done" || t.stage == "failed") {
                    following = false
                    state.loadModelChoices(pc)
                    state.modelOffers(pc) { offers = it }
                }
            }
        }
    }
    val toFetch = offers.orEmpty().filter { !it.installed }
    val running = task
    var query by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf("") }
    var found by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<List<uniffi.po_mobile.ModelFoundRec>?>(null) }
    var searching by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    var askingFile by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<uniffi.po_mobile.ModelFoundRec?>(null) }
    Column(Modifier.fillMaxWidth().padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (toFetch.isNotEmpty() || running != null) Text(stringResource(R.string.md_to_download), fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant, fontSize = 13.sp)
        if (running != null && (following || running.stage == "failed")) {
            val fraction = if (running.totalBytes > 0u) (running.doneBytes.toFloat() / running.totalBytes.toFloat()).coerceIn(0f, 1f) else 0f
            Text("${running.folder} \u00B7 ${running.doneBytes / 1_048_576u} / ${running.totalBytes / 1_048_576u} Mo", fontSize = 12.sp)
            if (running.stage != "failed") androidx.compose.material3.LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
            running.error?.let { Text(it, fontSize = 12.sp, color = MaterialTheme.colorScheme.error) }
        }
        if (!following) toFetch.forEach { o ->
            CutCard(MaterialTheme.colorScheme.outlineVariant, onClick = { asking = o }) {
                Text(o.name, fontWeight = FontWeight.SemiBold)
                Text("${o.quant} \u00B7 ${"%.1f".format(o.bytes.toDouble() / 1e9)} Go \u00B7 ${o.fit}", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (o.about.isNotBlank()) Text(o.about, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        // Any GGUF model of Hugging Face, searched by the PC: each with its size and how it would run.
        if (withSearch) Text(stringResource(R.string.hf_title), fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant, fontSize = 13.sp, modifier = Modifier.padding(top = 8.dp))
        if (withSearch) Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            androidx.compose.material3.OutlinedTextField(
                query, { query = it }, Modifier.weight(1f), singleLine = true,
                placeholder = { Text(stringResource(R.string.hf_hint), fontSize = 13.sp) },
            )
            if (searching) androidx.compose.material3.CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
            else ActionPill(stringResource(R.string.hf_search), on = query.trim().length >= 2) {
                if (query.trim().length >= 2) {
                    searching = true
                    state.modelSearch(pc, query.trim()) { found = it ?: found; searching = false }
                }
            }
        }
        found?.let { list ->
            if (list.isEmpty()) Text(stringResource(R.string.hf_none), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            list.forEach { f ->
                val fit = when (f.fit) {
                    "vram" -> R.string.md_fit_vram
                    "vram_split" -> R.string.md_fit_split
                    else -> R.string.md_fit_ram
                }
                CutCard(MaterialTheme.colorScheme.outlineVariant, onClick = { if (!f.installed && !following) askingFile = f }) {
                    Text(f.file.substringAfterLast('/'), fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                    Text("${f.repo} \u00B7 ${"%.1f".format(f.bytes.toDouble() / 1e9)} Go", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (f.installed) Text(stringResource(R.string.hf_have), fontSize = 12.sp, color = LocalPo.current.ok)
                    else Text(stringResource(fit), fontSize = 12.sp, color = LocalPo.current.todo)
                }
            }
        }
    }
    askingFile?.let { f ->
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { askingFile = null },
            title = { Text(stringResource(R.string.md_download_title, f.file.substringAfterLast('/'))) },
            text = { Text("${f.repo}\n${"%.1f".format(f.bytes.toDouble() / 1e9)} Go") },
            confirmButton = { androidx.compose.material3.TextButton(onClick = { askingFile = null; state.modelDownloadFile(pc, f.repo, f.file) { following = true } }) { Text(stringResource(R.string.hf_get)) } },
            dismissButton = { androidx.compose.material3.TextButton(onClick = { askingFile = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    asking?.let { o ->
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { asking = null },
            title = { Text(stringResource(R.string.md_download_title, o.name)) },
            text = { Text(stringResource(R.string.md_download_text, o.quant, "%.1f".format(o.bytes.toDouble() / 1e9))) },
            confirmButton = { androidx.compose.material3.TextButton(onClick = { asking = null; state.modelDownload(pc, o.id, o.quant) { following = true } }) { Text(stringResource(R.string.md_download)) } },
            dismissButton = { androidx.compose.material3.TextButton(onClick = { asking = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}


/** Everything Po knows of a model: what it is, how it would run, and what it measured here. */
@Composable
private fun ModelDetails(m: ModelChoiceRec, onOptimize: (() -> Unit)?, kept: ((((uniffi.po_mobile.OptimizeRec?) -> Unit)) -> Unit)?, onClose: () -> Unit) {
    // The optimization kept for it on this PC, if it was optimized: its best setting, at a glance.
    var optimized by remember(m.id) { mutableStateOf<uniffi.po_mobile.OptimizeRec?>(null) }
    LaunchedEffect(m.id) { kept?.invoke { optimized = it } }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(m.label, fontWeight = FontWeight.Bold) },
        text = {
            Column(Modifier.verticalScroll(androidx.compose.foundation.rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                ModelFacts(m.engine, m.quant, m.origin, m.params, m.context, m.sizeMib, m.variant)
                Overline(stringResource(R.string.md_measured_title))
                val writing = m.measuredWriting
                if (writing == null) {
                    Text(stringResource(R.string.md_measured_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else {
                    DetailLine(stringResource(R.string.md_d_writing), "${writing.toInt()} tok/s")
                    m.measuredReading?.let { DetailLine(stringResource(R.string.md_d_reading), "${it.toInt()} tok/s") }
                    m.measuredFirstMs?.let { DetailLine(stringResource(R.string.md_d_first), "%.1f s".format(it.toInt() / 1000.0)) }
                    if (m.measuredLongest.toInt() > 0) DetailLine(stringResource(R.string.md_d_longest), "${m.measuredLongest.toInt() / 1000}k tokens")
                    DetailLine(stringResource(R.string.md_d_answers), m.measuredAnswers.toString())
                }
                Overline(stringResource(R.string.md_estimated_title))
                val fit = when (m.fit) {
                    "vram" -> R.string.md_fit_vram
                    "vram_split" -> R.string.md_fit_split
                    "vram_ram" -> R.string.md_fit_ram
                    "too_big" -> R.string.md_too_big
                    else -> null
                }
                fit?.let { Text(stringResource(it), fontSize = 13.sp) }
                optimized?.let { o ->
                    Overline(stringResource(if (o.otherMachine) R.string.op_card_title_other else R.string.op_card_title))
                    val speed = o.bestWriteTps?.let { " · ${it.toInt()} tok/s" } ?: ""
                    Text((o.bestLabel ?: "") + speed, fontSize = 13.sp, color = if (o.stale) LocalPo.current.warn else LocalPo.current.ok)
                    if (!o.otherMachine) Text(stringResource(if (o.applied) R.string.op_card_applied else R.string.op_card_not_applied, o.date), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    // Another engine build now: said by name, not yet optimized on it.
                    if (o.stale && !o.otherMachine && o.engineNow.isNotBlank()) Text(stringResource(R.string.op_engine_changed, o.engineLabel, o.engineNow), fontSize = 12.sp, color = LocalPo.current.warn)
                    else if (o.stale) Text(stringResource(R.string.op_stale), fontSize = 12.sp, color = LocalPo.current.warn)
                }
                m.file?.let { Text(it, fontSize = 11.sp, fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.close)) } },
        // Po finds this model's best settings on this PC: placement on the cards, engine settings.
        dismissButton = onOptimize?.let { go -> { TextButton(onClick = go) { Text(stringResource(R.string.op_short)) } } },
    )
}

@Composable
private fun DetailLine(label: String, value: String) {
    Row(Modifier.fillMaxWidth()) {
        Text(label, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
        Text(value, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}
