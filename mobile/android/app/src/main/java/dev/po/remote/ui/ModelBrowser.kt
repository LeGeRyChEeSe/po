package dev.po.remote.ui

import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import kotlinx.coroutines.delay
import uniffi.po_mobile.ModelChoiceRec
import uniffi.po_mobile.ModelFoundRec

/** The ways the models page sorts: each with its natural direction (true: largest first). */
internal object ModelSort {
    val all = listOf("name" to false, "speed" to true, "size" to false, "context" to true, "fit" to false, "engine" to false)

    fun label(key: String): Int = when (key) {
        "speed" -> R.string.ml_sort_speed
        "size" -> R.string.ml_sort_size
        "context" -> R.string.ml_sort_context
        "fit" -> R.string.ml_sort_fit
        "engine" -> R.string.ml_sort_engine
        else -> R.string.ml_sort_name
    }

    private fun fitRank(fit: String?): Int = when (fit) {
        "vram" -> 0
        "vram_split" -> 1
        "vram_ram" -> 2
        "too_big" -> 3
        else -> 4
    }

    /** `list` sorted by `key`: what is unknown (a speed never measured) always last, then by name. */
    fun sorted(list: List<ModelChoiceRec>, key: String, desc: Boolean): List<ModelChoiceRec> {
        val name = compareBy<ModelChoiceRec> { it.label.lowercase() }
        val value: (ModelChoiceRec) -> Long? = when (key) {
            "speed" -> { m -> (m.measuredWriting ?: m.optimizedWriting)?.toLong() }
            "size" -> { m -> m.sizeMib.toLong().takeIf { it > 0 } }
            "context" -> { m -> m.context.toLong().takeIf { it > 0 } }
            "fit" -> { m -> fitRank(m.fit).toLong() }
            else -> { _ -> null }
        }
        val primary: Comparator<ModelChoiceRec> = when (key) {
            "name" -> if (desc) name.reversed() else name
            "engine" -> compareBy<ModelChoiceRec> { it.engine.lowercase() }.let { if (desc) it.reversed() else it }.then(name)
            else -> Comparator<ModelChoiceRec> { a, b ->
                val (x, y) = value(a) to value(b)
                when {
                    x == null && y == null -> 0
                    x == null -> 1
                    y == null -> -1
                    desc -> y.compareTo(x)
                    else -> x.compareTo(y)
                }
            }.then(name)
        }
        return list.sortedWith(primary)
    }

    /** Whether every word of `query` is in what is said of the model (its name, quant, publisher, file...). */
    fun matches(m: ModelChoiceRec, query: String): Boolean {
        val words = query.lowercase().split(' ').filter { it.isNotBlank() }
        if (words.isEmpty()) return true
        val text = listOfNotNull(m.label, m.id, m.quant, m.variant, m.origin, m.params, m.engine, m.file?.substringAfterLast('/')?.substringAfterLast('\\'))
            .joinToString(" ").lowercase()
        val loose = text.replace('-', ' ').replace('_', ' ')
        return words.all { text.contains(it) || loose.contains(it) }
    }
}

/**
 * The models page: one search bar for the models of this PC (first, said installed) and those of
 * Hugging Face (after them, apart, never one the PC already has), a sort button, the favourites in
 * a card of their own at the top. Each model starts by its own button, once confirmed.
 */
@Composable
internal fun ModelBrowser(state: AppState, pc: String, onSettings: (ModelChoiceRec) -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    var asking by remember { mutableStateOf<ModelChoiceRec?>(null) }
    var online by remember { mutableStateOf<List<ModelFoundRec>?>(null) }
    var searching by remember { mutableStateOf(false) }
    var download by remember { mutableStateOf<ModelFoundRec?>(null) }
    var askingPack by remember { mutableStateOf<uniffi.po_mobile.PackRec?>(null) }
    LaunchedEffect(pc) { state.loadPacks(pc) }
    val q = query.trim()
    // Hugging Face is asked once the typing pauses, for the words typed then only.
    LaunchedEffect(q) {
        online = null
        searching = false
        if (q.length < 2) return@LaunchedEffect
        delay(700)
        searching = true
        state.modelSearch(pc, q) { found -> if (query.trim() == q) { online = found ?: emptyList(); searching = false } }
    }
    SearchAndSort(state, query, { query = it })

    val all = state.modelChoices
    if (all == null) {
        Box(Modifier.fillMaxWidth().height(80.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp) }
        return
    }
    val shown = ModelSort.sorted(all.filter { ModelSort.matches(it, q) }, state.modelSort, state.modelSortDesc)
    val card = @Composable { m: ModelChoiceRec ->
        ModelChoiceCard(
            m,
            onOptimize = { state.go(dev.po.remote.Screen.Optimize(pc, m.id, m.label)) },
            kept = { done -> state.optimizeSaved(pc, m.id, done) },
            onSettings = { onSettings(m) },
            onFavorite = { on -> state.setFavorite(pc, m.id, on) },
        ) { asking = m }
    }
    // The favourites: a card of their own, first.
    val favorites = shown.filter { it.favorite }
    if (favorites.isNotEmpty()) {
        Column(
            Modifier.fillMaxWidth().border(1.dp, LocalPo.current.warn.copy(alpha = 0.5f), CardShape).padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(PoIcons.Star, null, Modifier.size(16.dp), tint = LocalPo.current.warn)
                Overline(stringResource(R.string.ml_favorites), color = LocalPo.current.warn, modifier = Modifier.padding(start = 6.dp))
            }
            favorites.forEach { card(it) }
        }
    }
    // The PC's packs: started as a model is, the new conversations then working with them.
    val packs = state.packs?.packs.orEmpty().filter { packMatches(it, q) }
    if (packs.isNotEmpty()) {
        Overline(stringResource(R.string.pk_section), modifier = Modifier.padding(top = 4.dp))
        packs.forEach { p -> PackLaunchCard(p, current = state.usage?.packId == p.id, launchLabel = stringResource(R.string.ml_launch)) { askingPack = p } }
    }
    // This PC's models: installed, said so.
    val rest = shown.filter { !it.favorite }
    Overline(stringResource(R.string.ml_on_pc) + " · " + stringResource(R.string.ml_installed) + " (${shown.size})", color = LocalPo.current.ok, modifier = Modifier.padding(top = 4.dp))
    if (shown.isEmpty() && q.isNotEmpty()) Text(stringResource(R.string.ml_on_pc_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    rest.forEach { card(it) }

    if (q.length >= 2) {
        // Hugging Face, after: only what this PC does not have (same file, same publisher).
        Overline(stringResource(R.string.ml_online), modifier = Modifier.padding(top = 8.dp))
        val found = online
        when {
            searching || found == null -> Box(Modifier.fillMaxWidth().height(60.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp) }
            else -> {
                val missing = found.filter { !it.installed }
                if (missing.isEmpty()) Text(stringResource(R.string.ml_online_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                missing.forEach { f -> OnlineCard(f) { download = f } }
            }
        }
    } else {
        // Nothing searched: what Po recommends for this PC.
        ModelOffers(state, pc, withSearch = false)
    }

    asking?.let { m -> LaunchAsk(state, pc, m) { asking = null } }
    askingPack?.let { p -> PackLaunch(state, pc, p) { askingPack = null } }
    download?.let { f ->
        AlertDialog(
            onDismissRequest = { download = null },
            title = { Text(stringResource(R.string.md_download_title, f.file.substringAfterLast('/'))) },
            text = { Text("${f.repo}\n${"%.1f".format(f.bytes.toDouble() / 1e9)} Go") },
            // The download is followed with the recommended ones, shown again once the search is cleared.
            confirmButton = { TextButton(onClick = { download = null; state.modelDownloadFile(pc, f.repo, f.file) { query = "" } }) { Text(stringResource(R.string.hf_get)) } },
            dismissButton = { TextButton(onClick = { download = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

/** The search bar, and beside it the sort button: its menu names each order, the current one marked. */
@Composable
internal fun SearchAndSort(state: AppState, query: String, onQuery: (String) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(
            query, onQuery, Modifier.weight(1f), singleLine = true,
            placeholder = { Text(stringResource(R.string.ml_search_hint), fontSize = 13.sp) },
            leadingIcon = { Icon(Icons.Default.Search, null) },
            trailingIcon = if (query.isNotEmpty()) ({ IconButton(onClick = { onQuery("") }) { Icon(Icons.Default.Close, stringResource(R.string.ml_clear)) } }) else null,
        )
        Box {
            IconButton(onClick = { menu = true }) { Icon(PoIcons.Sort, stringResource(R.string.ml_sort), tint = MaterialTheme.colorScheme.primary) }
            DropdownMenu(menu, { menu = false }) {
                ModelSort.all.forEach { (key, natural) ->
                    val current = state.modelSort == key
                    val arrow = if (current) (if (state.modelSortDesc) " ↓" else " ↑") else ""
                    DropdownMenuItem(
                        text = {
                            Text(
                                stringResource(ModelSort.label(key)) + arrow + if (current) " · " + stringResource(if (state.modelSortDesc) R.string.ml_sort_desc else R.string.ml_sort_asc) else "",
                                fontWeight = if (current) FontWeight.SemiBold else FontWeight.Normal,
                                color = if (current) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                            )
                        },
                        // The current order touched again turns round; another starts in its natural direction.
                        onClick = {
                            if (current) state.modelSortDesc = !state.modelSortDesc else { state.modelSort = key; state.modelSortDesc = natural }
                            menu = false
                        },
                    )
                }
            }
        }
    }
    Text(
        stringResource(R.string.ml_sort) + " : " + stringResource(ModelSort.label(state.modelSort)) + if (state.modelSortDesc) " ↓" else " ↑",
        fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** A model of Hugging Face the PC does not have: its file, who published it, its size, how it would run. */
@Composable
private fun OnlineCard(f: ModelFoundRec, onGet: () -> Unit) {
    val fit = when (f.fit) {
        "vram" -> R.string.md_fit_vram
        "vram_split" -> R.string.md_fit_split
        else -> R.string.md_fit_ram
    }
    CutCard(MaterialTheme.colorScheme.outlineVariant) {
        Text(f.file.substringAfterLast('/'), fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
        Text("${f.repo} · ${"%.1f".format(f.bytes.toDouble() / 1e9)} Go", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(fit), fontSize = 12.sp, color = if (f.fit == "vram_ram") MaterialTheme.colorScheme.onSurfaceVariant else LocalPo.current.ok, modifier = Modifier.weight(1f))
            ActionPill(stringResource(R.string.hf_get), on = true, onClick = onGet)
        }
    }
}
