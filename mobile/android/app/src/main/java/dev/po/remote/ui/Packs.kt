package dev.po.remote.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import kotlinx.coroutines.delay
import uniffi.po_mobile.InputRec
import uniffi.po_mobile.PackModelRec
import uniffi.po_mobile.PackRec
import uniffi.po_mobile.PackRoleRec

/** The roles a pack's model can take, in the order Po gives them, when the PC has not said yet. */
private val ROLES = listOf("plan", "build", "review", "explore", "test", "summarize")

/** A role's name, as the app writes it. */
@Composable
internal fun roleLabel(role: String): String = stringResource(
    when (role) {
        "plan" -> R.string.pk_role_plan
        "build" -> R.string.pk_role_build
        "review" -> R.string.pk_role_review
        "explore" -> R.string.pk_role_explore
        "test" -> R.string.pk_role_test
        "summarize" -> R.string.pk_role_summarize
        else -> R.string.pk_role_other
    },
)

/** What `/model` takes to choose a pack, as a model. */
internal fun packPick(id: String) = "pack:$id"

/** Whether every word of `query` is in the pack's name or the names of its models. */
internal fun packMatches(p: PackRec, query: String): Boolean {
    val words = query.lowercase().split(' ').filter { it.isNotBlank() }
    if (words.isEmpty()) return true
    val text = (listOf(p.name, p.id) + p.models.map { it.id }).joinToString(" ").lowercase()
    val loose = text.replace('-', ' ').replace('_', ' ')
    return words.all { text.contains(it) || loose.contains(it) }
}

/**
 * A pack among the models to start: its name, its default model (started first), who does
 * what, and its own button - started as a model is, the new conversations then work with it.
 */
@Composable
internal fun PackLaunchCard(p: PackRec, current: Boolean, launchLabel: String, onLaunch: () -> Unit) {
    CutCard(if (current) LocalPo.current.ok else MaterialTheme.colorScheme.primary) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(p.name, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            Text(stringResource(R.string.pk_tag), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold)
        }
        PackLine(stringResource(R.string.pk_default), p.default, strong = true)
        val picked = p.autoPicks.associateBy { it.role }
        val roles = (p.roles.map { it.role } + p.autoPicks.map { it.role }).distinct()
        roles.forEach { role ->
            val auto = picked[role]
            val model = auto?.let { stringResource(R.string.pk_auto_pick, it.model, it.score.toInt()) } ?: p.roles.first { it.role == role }.model
            PackLine(roleLabel(role), model, strong = false)
        }
        if (p.auto) Text(stringResource(R.string.pk_auto_on_short), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.pk_models_count, p.models.size), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
            if (current) Text(stringResource(R.string.pk_active), fontSize = 13.sp, color = LocalPo.current.ok, fontWeight = FontWeight.SemiBold)
            else LaunchButton(launchLabel, onLaunch)
        }
    }
}

/**
 * Starting a pack on the PC: its default model, confirmed as any model is (beside or in place of
 * what runs); the new conversations then work with the pack. Its default model not on the PC
 * yet: started straight away, the PC says why it cannot.
 */
@Composable
internal fun PackLaunch(state: AppState, pc: String, p: PackRec, onClose: () -> Unit) {
    val first = state.modelChoices?.firstOrNull { it.id == p.default }
    if (first == null) {
        LaunchedEffect(p.id) { state.loadModelAs(pc, packPick(p.id), null); onClose() }
        return
    }
    LaunchAsk(state, pc, first, loadId = packPick(p.id), title = p.name, onClose = onClose)
}

/** A Hugging Face file's model name, as Po names it once downloaded: its file name without `.gguf`. */
private fun stemOf(file: String): String = file.substringAfterLast('/').removeSuffix(".gguf").removeSuffix(".GGUF")

/**
 * The packs tab: the PC's model packs, each saying which model does what, chosen for the open
 * session like a model, changed or removed; and the button that makes a new one.
 */
@Composable
internal fun PacksTab(state: AppState, pc: String) {
    LaunchedEffect(pc) {
        state.loadPacks(pc)
        state.loadModelChoices(pc)
    }
    // While a pack's model downloads, the tab follows it: said downloaded once it is on the PC.
    val downloading = state.packs?.packs?.any { p -> p.models.any { !it.onPc } } == true
    LaunchedEffect(pc, downloading) {
        while (downloading) {
            delay(5000)
            state.loadPacks(pc)
        }
    }
    var editing by remember { mutableStateOf<PackRec?>(null) }
    var removing by remember { mutableStateOf<PackRec?>(null) }
    Text(stringResource(R.string.pk_intro), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    OutlinedButton(onClick = { editing = PackRec("", "", emptyList(), "", emptyList(), false, emptyList()) }, Modifier.fillMaxWidth()) {
        Text(stringResource(R.string.pk_new))
    }
    val packs = state.packs
    if (packs == null) {
        Box(Modifier.fillMaxWidth().heightIn(min = 80.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp) }
        return
    }
    if (packs.packs.isEmpty()) Text(stringResource(R.string.pk_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    val roles = packs.roles.ifEmpty { ROLES }
    // The pack the open session on this PC uses, if any.
    val inSession = state.open?.takeIf { it.first == pc }?.let { state.status?.pack }
    packs.packs.forEach { p ->
        PackCard(
            p, roles,
            current = inSession == p.id,
            onUse = state.open?.takeIf { it.first == pc }?.let { { state.send(InputRec.Command("/model ${packPick(p.id)}")) } },
            onEdit = { editing = p },
            onRemove = { removing = p },
        )
    }
    editing?.let { p -> PackEditor(state, pc, p, roles) { editing = null } }
    removing?.let { p ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text(stringResource(R.string.pk_remove_title, p.name)) },
            text = { Text(stringResource(R.string.pk_remove_text)) },
            confirmButton = { TextButton(onClick = { removing = null; state.removePack(pc, p.id) }) { Text(stringResource(R.string.pk_remove)) } },
            dismissButton = { TextButton(onClick = { removing = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

/** A pack: its name, its default model, then each role and its model; its models still to download said so. */
@Composable
private fun PackCard(p: PackRec, roles: List<String>, current: Boolean, onUse: (() -> Unit)?, onEdit: () -> Unit, onRemove: () -> Unit) {
    CutCard(if (current) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant, onClick = onEdit) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(p.name, Modifier.weight(1f), fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            Text(packPick(p.id), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        PackLine(stringResource(R.string.pk_default), p.default, strong = true)
        if (p.auto) Text(stringResource(R.string.pk_auto_on_short), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary)
        roles.forEach { role ->
            // In auto mode, the model the role goes to now when its figures say so, else the one set.
            val picked = p.autoPicks.firstOrNull { it.role == role }
            val given = p.roles.firstOrNull { it.role == role }?.model
            when {
                picked != null -> PackLine(roleLabel(role), stringResource(R.string.pk_auto_pick, picked.model, picked.score.toInt()), strong = false)
                given != null -> PackLine(roleLabel(role), given, strong = false)
            }
        }
        val missing = p.models.filter { !it.onPc }
        if (missing.isNotEmpty()) {
            Text(stringResource(R.string.pk_downloading, missing.joinToString(", ") { it.id }), fontSize = 12.sp, color = Tone.Running.color())
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            if (onUse != null) ActionPill(stringResource(if (current) R.string.pk_used else R.string.pk_use), on = current, onClick = onUse)
            ActionPill(stringResource(R.string.pk_edit), onClick = onEdit)
            ActionPill(stringResource(R.string.pk_remove), color = MaterialTheme.colorScheme.error, onClick = onRemove)
        }
    }
}

@Composable
private fun PackLine(label: String, model: String, strong: Boolean) {
    Row {
        Text(label, Modifier.padding(end = 8.dp), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(model, Modifier.weight(1f), fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = if (strong) FontWeight.SemiBold else FontWeight.Normal)
    }
}

/**
 * Making or changing a pack: its name, its models (of the PC, or of Hugging Face - downloaded once
 * saved), the default one, and a model for each role that should not take the default.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PackEditor(state: AppState, pc: String, start: PackRec, roles: List<String>, onClose: () -> Unit) {
    var name by remember { mutableStateOf(start.name) }
    val models = remember { mutableStateListOf<PackModelRec>().apply { addAll(start.models) } }
    var default by remember { mutableStateOf(start.default) }
    val given = remember { mutableStateMapOf<String, String>().apply { start.roles.forEach { put(it.role, it.model) } } }
    var auto by remember { mutableStateOf(start.auto) }
    var adding by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf(false) }
    // A model taken out takes its roles with it; the default goes to the first one left.
    fun drop(id: String) {
        models.removeAll { it.id == id }
        given.entries.removeAll { it.value == id }
        if (default == id) default = models.firstOrNull()?.id ?: ""
    }
    val ready = name.isNotBlank() && models.size >= 2 && models.any { it.id == default }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(stringResource(if (start.id.isEmpty()) R.string.pk_new else R.string.pk_edit_title), style = MaterialTheme.typography.titleMedium)
            OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), singleLine = true, label = { Text(stringResource(R.string.pk_name)) })

            // The models, the default one marked by its radio button.
            Overline(stringResource(R.string.pk_models))
            if (models.isEmpty()) Text(stringResource(R.string.pk_models_hint), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            models.forEach { m ->
                Row(Modifier.fillMaxWidth().clickable { default = m.id }, verticalAlignment = Alignment.CenterVertically) {
                    RadioButton(selected = default == m.id, onClick = { default = m.id })
                    Column(Modifier.weight(1f)) {
                        Text(m.id, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val note = when {
                            default == m.id -> stringResource(R.string.pk_default_note)
                            !m.onPc -> stringResource(R.string.pk_from_hub, m.repo ?: "")
                            else -> null
                        }
                        if (note != null) Text(note, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    IconButton(onClick = { drop(m.id) }) { Icon(Icons.Default.Close, stringResource(R.string.pk_drop)) }
                }
            }
            OutlinedButton(onClick = { adding = true }, Modifier.fillMaxWidth()) { Text(stringResource(R.string.pk_add)) }

            // Each role: the default, or one of the pack's models.
            if (models.size >= 2) {
                Overline(stringResource(R.string.pk_roles))
                roles.forEach { role ->
                    RolePicker(roleLabel(role), given[role], default, models.map { it.id }) { chosen ->
                        if (chosen == null || chosen == default) given.remove(role) else given[role] = chosen
                    }
                }
            }
            // Auto mode: each role to the model that did best in it (the Scores tab), once seen enough.
            if (models.size >= 2) {
                Row(Modifier.fillMaxWidth().clickable { auto = !auto }, verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text(stringResource(R.string.pk_auto), fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                        Text(stringResource(R.string.pk_auto_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    androidx.compose.material3.Switch(checked = auto, onCheckedChange = { auto = it })
                }
            }
            if (!ready) Text(stringResource(R.string.pk_needs), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedButton(onClick = onClose, Modifier.weight(1f)) { Text(stringResource(R.string.cancel)) }
                androidx.compose.material3.Button(
                    onClick = {
                        saving = true
                        val roleList = roles.mapNotNull { r -> given[r]?.takeIf { it != default }?.let { PackRoleRec(r, it) } }
                        state.savePack(pc, PackRec(start.id, name.trim(), models.toList(), default, roleList, auto, emptyList())) { saving = false; onClose() }
                    },
                    enabled = ready && !saving,
                    modifier = Modifier.weight(1f),
                ) { Text(stringResource(R.string.pk_save)) }
            }
        }
    }
    if (adding) PackModelPicker(state, pc, models.map { it.id }, onClose = { adding = false }) { m ->
        adding = false
        if (models.none { it.id.equals(m.id, ignoreCase = true) }) models.add(m)
        if (default.isEmpty()) default = m.id
    }
}

/** A role and the model that takes it: the default unless another is chosen. */
@Composable
private fun RolePicker(label: String, chosen: String?, default: String, models: List<String>, onPick: (String?) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(0.4f), fontSize = 14.sp)
        Box(Modifier.weight(0.6f)) {
            Text(
                chosen ?: stringResource(R.string.pk_role_default, default),
                Modifier.fillMaxWidth().clickable { open = true }.padding(vertical = 10.dp),
                fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (chosen == null) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.primary,
                fontWeight = if (chosen == null) FontWeight.Normal else FontWeight.SemiBold,
            )
            DropdownMenu(open, { open = false }) {
                DropdownMenuItem(text = { Text(stringResource(R.string.pk_role_default, default)) }, onClick = { open = false; onPick(null) })
                models.filter { it != default }.forEach { m -> DropdownMenuItem(text = { Text(m) }, onClick = { open = false; onPick(m) }) }
            }
        }
    }
}

/** Choosing a model for a pack: those of the PC first, then Hugging Face's for what is typed. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PackModelPicker(state: AppState, pc: String, taken: List<String>, onClose: () -> Unit, onPick: (PackModelRec) -> Unit) {
    var query by remember { mutableStateOf("") }
    var online by remember { mutableStateOf<List<uniffi.po_mobile.ModelFoundRec>?>(null) }
    val q = query.trim()
    LaunchedEffect(q) {
        online = null
        if (q.length < 2) return@LaunchedEffect
        delay(700)
        state.modelSearch(pc, q) { found -> if (query.trim() == q) online = found ?: emptyList() }
    }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(stringResource(R.string.pk_add), style = MaterialTheme.typography.titleMedium)
            OutlinedTextField(
                query, { query = it }, Modifier.fillMaxWidth(), singleLine = true,
                placeholder = { Text(stringResource(R.string.ml_search_hint), fontSize = 13.sp) },
                leadingIcon = { Icon(Icons.Default.Search, null) },
            )
            val local = state.modelChoices.orEmpty().filter { ModelSort.matches(it, q) && taken.none { t -> t.equals(it.id, ignoreCase = true) } }
            Overline(stringResource(R.string.ml_on_pc), color = LocalPo.current.ok)
            if (local.isEmpty()) Text(stringResource(R.string.ml_on_pc_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            local.forEach { m ->
                PickRow(m.label, listOfNotNull(engineName(m.engine), m.quant, m.variant, if (m.sizeMib > 0u) "%.1f Go".format(m.sizeMib.toDouble() / 1024) else null).joinToString(" · ")) {
                    onPick(PackModelRec(m.id, null, null, true))
                }
            }
            if (q.length >= 2) {
                Overline(stringResource(R.string.ml_online), modifier = Modifier.padding(top = 6.dp))
                val found = online
                if (found == null) {
                    Box(Modifier.fillMaxWidth().heightIn(min = 50.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) }
                } else {
                    val missing = found.filter { !it.installed && taken.none { t -> t.equals(stemOf(it.file), ignoreCase = true) } }
                    if (missing.isEmpty()) Text(stringResource(R.string.ml_online_none), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    missing.forEach { f ->
                        PickRow(f.file.substringAfterLast('/'), "${f.repo} · ${"%.1f".format(f.bytes.toDouble() / 1e9)} Go · " + stringResource(R.string.pk_after_save)) {
                            onPick(PackModelRec(stemOf(f.file), f.repo, f.file, false))
                        }
                    }
                }
            } else {
                Text(stringResource(R.string.pk_hub_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun PickRow(title: String, detail: String, onClick: () -> Unit) {
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 8.dp)) {
        Text(title, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (detail.isNotBlank()) Text(detail, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}
