package dev.po.remote.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.AccountCircle
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.DateRange
import androidx.compose.material.icons.filled.Email
import androidx.compose.material.icons.filled.Face
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.List
import androidx.compose.material.icons.filled.LocationOn
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.ShoppingCart
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.ThumbUp
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.PlaceRec
import uniffi.po_mobile.ProjectRec

/** The colours a project can take, by the name the PC keeps. */
internal val ProjectColors: List<Pair<String, Color>> = listOf(
    "rose" to Color(0xFFF28FAD), "amber" to Color(0xFFF0B45A), "moss" to Color(0xFF7CC67A), "teal" to Color(0xFF3FB8A6),
    "sky" to Color(0xFF58A9E8), "violet" to Color(0xFFA98BFF), "slate" to Color(0xFF8A94A6), "coral" to Color(0xFFF07F62),
)

/** The icons a project can take, by name. */
internal val ProjectIcons: List<Pair<String, ImageVector>> = listOf(
    "home" to Icons.Default.Home, "star" to Icons.Default.Star, "heart" to Icons.Default.Favorite, "build" to Icons.Default.Build,
    "face" to Icons.Default.Face, "mail" to Icons.Default.Email, "call" to Icons.Default.Call, "place" to Icons.Default.LocationOn,
    "cart" to Icons.Default.ShoppingCart, "like" to Icons.Default.ThumbUp, "lock" to Icons.Default.Lock, "person" to Icons.Default.Person,
    "search" to Icons.Default.Search, "gear" to Icons.Default.Settings, "info" to Icons.Default.Info, "warning" to Icons.Default.Warning,
    "date" to Icons.Default.DateRange, "bell" to Icons.Default.Notifications, "play" to Icons.Default.PlayArrow, "account" to Icons.Default.AccountCircle,
    "list" to Icons.Default.List, "flask" to PoIcons.Flask, "chip" to PoIcons.Hardware, "file" to PoIcons.File,
    "image" to PoIcons.Image, "camera" to PoIcons.Camera, "brain" to PoIcons.Brain, "mic" to PoIcons.Mic,
    "plan" to PoIcons.Plan, "branch" to PoIcons.Branch, "fork" to PoIcons.Fork, "auto" to PoIcons.Auto,
)

/** A project's colour: the one the user chose, else one picked from its name (always the same). */
internal fun projectColor(p: ProjectRec): Color =
    ProjectColors.firstOrNull { it.first == p.color }?.second ?: ProjectColors[Math.floorMod(p.path.lowercase().hashCode(), ProjectColors.size)].second

/** How the projects page shows them. */
private enum class View { Cards, Grid, List }

/**
 * The projects: every folder the user works in, on each PC, as cards, a grid or a list. A tap
 * opens its conversations, a long press changes its name, colour or icon; "+" creates or imports
 * one, from any folder of the PC or a network share.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ProjectsScreen(state: AppState) {
    var view by remember { mutableStateOf(View.entries.firstOrNull { it.name == state.projectsView } ?: View.Cards) }
    var adding by remember { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf<Pair<String, ProjectRec>?>(null) }
    val pcs = state.pcs.filter { it.reachable }
    LaunchedEffect(pcs.map { it.id }) {
        pcs.forEach { state.loadProjects(it.id) }
        while (true) {
            kotlinx.coroutines.delay(6000)
            pcs.forEach { state.refreshProjects(it.id) }
        }
    }
    Ground {
    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize().statusBarsPadding()) {
            Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 8.dp, top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = { state.back() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back)) }
                Text(stringResource(R.string.cp_projects), fontSize = 22.sp, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                // The three ways to see them, one tap each.
                Row(Modifier.clip(RoundedCornerShape(12.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).padding(3.dp)) {
                    View.entries.forEach { v ->
                        val on = v == view
                        Box(
                            Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(if (on) MaterialTheme.colorScheme.primary else Color.Transparent)
                                .clickable { view = v; state.chooseProjectsView(v.name) },
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                when (v) { View.Cards -> "▭"; View.Grid -> "▦"; View.List -> "☰" },
                                color = if (on) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant, fontSize = 16.sp,
                            )
                        }
                    }
                }
            }
            if (pcs.isEmpty()) Text(state.pcsError ?: stringResource(R.string.no_pc), Modifier.padding(24.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
            val columns = if (view == View.Grid) 2 else 1
            LazyVerticalGrid(
                GridCells.Fixed(columns), Modifier.weight(1f),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 110.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(if (view == View.List) 2.dp else 10.dp),
            ) {
                pcs.forEach { pc ->
                    val list = state.projects[pc.id].orEmpty()
                    // The PC's name only when there are several.
                    if (pcs.size > 1) item(span = { GridItemSpan(columns) }) { Overline(pc.name, modifier = Modifier.padding(top = 8.dp)) }
                    if (list.isEmpty() && state.projectsLoading[pc.id] != true) {
                        item(span = { GridItemSpan(columns) }) { EmptyProjects { adding = pc.id } }
                    }
                    items(list, key = { pc.id + it.path }) { p ->
                        val open = { state.openProject(pc.id, p) }
                        val edit = { editing = pc.id to p }
                        when (view) {
                            View.Cards -> ProjectCard(state, pc.id, p, open, edit)
                            View.Grid -> ProjectTile(state, pc.id, p, open, edit)
                            View.List -> ProjectLine(state, pc.id, p, open, edit)
                        }
                    }
                }
            }
        }
        if (pcs.isNotEmpty()) {
            Surface(
                Modifier.align(Alignment.BottomEnd).navigationBarsPadding().padding(20.dp).clip(RoundedCornerShape(28.dp)).clickable { adding = pcs.first().id },
                color = MaterialTheme.colorScheme.primary, shadowElevation = 6.dp,
            ) {
                Row(Modifier.padding(horizontal = 20.dp, vertical = 15.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Default.Add, null, tint = MaterialTheme.colorScheme.onPrimary)
                    Spacer(Modifier.width(6.dp))
                    Text(stringResource(R.string.pj_add), color = MaterialTheme.colorScheme.onPrimary, fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
    }
    adding?.let { pc -> AddProjectSheet(state, pc) { adding = null } }
    editing?.let { (pc, p) -> EditProjectSheet(state, pc, p) { editing = null } }
}

@Composable
private fun EmptyProjects(onAdd: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(vertical = 40.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Mascot(64.dp)
        Spacer(Modifier.height(14.dp))
        Text(stringResource(R.string.pj_empty), color = MaterialTheme.colorScheme.onSurfaceVariant)
        TextButton(onClick = onAdd) { Text(stringResource(R.string.pj_add)) }
    }
}

/** Its icon on its colour: the image chosen, else the icon chosen, else the name's first letter. */
@Composable
internal fun ProjectBadge(state: AppState, pc: String, p: ProjectRec, size: Int) {
    val color = projectColor(p)
    Box(Modifier.size(size.dp).clip(RoundedCornerShape((size / 3.2).dp)).background(color.copy(alpha = 0.22f)), contentAlignment = Alignment.Center) {
        val image = p.iconImage
        if (image != null) {
            PcImage(state, pc, image, Modifier.size(size.dp))
            return@Box
        }
        val icon = ProjectIcons.firstOrNull { it.first == p.icon }?.second
        if (icon != null) Icon(icon, null, Modifier.size((size * 0.5).dp), tint = color)
        else Text(p.name.take(1).uppercase(), color = color, fontWeight = FontWeight.Bold, fontSize = (size * 0.45).sp)
    }
}

@Composable
private fun Counts(p: ProjectRec) {
    if (p.live > 0u) {
        LiveDot(MaterialTheme.colorScheme.primary, 7.dp)
        Spacer(Modifier.width(5.dp))
        Text(stringResource(R.string.live_count, p.live.toInt()), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary)
        Spacer(Modifier.width(10.dp))
    }
    if (p.saved > 0u) Text(stringResource(R.string.pj_saved, p.saved.toInt()), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ProjectCard(state: AppState, pc: String, p: ProjectRec, onOpen: () -> Unit, onEdit: () -> Unit) {
    val color = projectColor(p)
    Box(Modifier.fillMaxWidth().clip(CardShape).combinedClickable(onClick = onOpen, onLongClick = onEdit)) {
        // Its background, under the card: seen at the right, fading to the card's colour where
        // its text is.
        val back = p.background
        if (back != null) {
            val card = MaterialTheme.colorScheme.surfaceContainer
            PcImage(state, pc, back, Modifier.matchParentSize(), alpha = 0.55f)
            Box(Modifier.matchParentSize().background(androidx.compose.ui.graphics.Brush.horizontalGradient(0f to card, 0.45f to card.copy(alpha = 0.85f), 1f to card.copy(alpha = 0.25f))))
        }
        CutCard(color, background = if (back != null) Color.Transparent else null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                ProjectBadge(state, pc, p, 44)
                Spacer(Modifier.width(14.dp))
                Column(Modifier.weight(1f)) {
                    Text(p.name, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    WhereLine(p)
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 2.dp)) { Counts(p) }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ProjectTile(state: AppState, pc: String, p: ProjectRec, onOpen: () -> Unit, onEdit: () -> Unit) {
    val color = projectColor(p)
    Column(
        Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(18.dp)).background(MaterialTheme.colorScheme.surfaceContainer)
            .border(1.dp, color.copy(alpha = 0.45f), RoundedCornerShape(18.dp)).combinedClickable(onClick = onOpen, onLongClick = onEdit).padding(14.dp),
        verticalArrangement = Arrangement.SpaceBetween,
    ) {
        ProjectBadge(state, pc, p, 48)
        Column {
            Text(p.name, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 2.dp)) { Counts(p) }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ProjectLine(state: AppState, pc: String, p: ProjectRec, onOpen: () -> Unit, onEdit: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).combinedClickable(onClick = onOpen, onLongClick = onEdit).padding(vertical = 10.dp, horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        ProjectBadge(state, pc, p, 30)
        Spacer(Modifier.width(12.dp))
        Text(p.name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
        Counts(p)
    }
}

/** What to do with a project: its name, its colour, its icon; or off the list. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun EditProjectSheet(state: AppState, pc: String, p: ProjectRec, onClose: () -> Unit) {
    var name by remember { mutableStateOf(p.name) }
    var color by remember { mutableStateOf(p.color) }
    var icon by remember { mutableStateOf(p.icon) }
    var removing by remember { mutableStateOf(false) }
    var pickingOnPc by remember { mutableStateOf<String?>(null) }
    // The project as the PC has it now: its images change while the sheet is open.
    val live = state.projects[pc]?.firstOrNull { it.path == p.path } ?: p
    var advice by remember { mutableStateOf<String?>(null) }
    val context = androidx.compose.ui.platform.LocalContext.current
    pickingOnPc?.let { kind ->
        ModalBottomSheet(onDismissRequest = { pickingOnPc = null }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
            Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 20.dp)) {
                FolderPicker(state, pc, null, stringResource(R.string.pi_pick_image), onBack = { pickingOnPc = null }, images = true, onFile = { file ->
                    pickingOnPc = null
                    state.projectImage(pc, p.path, kind, file, null, file) { advice = adviceText(context, kind, it) }
                }) { }
            }
        }
    }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                ProjectBadge(state, pc, live.copy(name = name, color = color, icon = icon), 48)
                Spacer(Modifier.width(14.dp))
                OutlinedTextField(name, { name = it }, singleLine = true, modifier = Modifier.weight(1f), label = { Text(stringResource(R.string.pj_name)) })
            }
            WhereLine(p, full = true)
            advice?.let { Text(it, fontSize = 13.sp, color = LocalPo.current.warn) }
            // The images: an icon and a background, from the phone or the PC.
            Overline(stringResource(R.string.pi_title), modifier = Modifier.padding(top = 6.dp))
            ProjectImagesEditor(state, pc, p.path, live.iconImage, live.background) { kind -> pickingOnPc = kind }
            Overline(stringResource(R.string.pj_color), modifier = Modifier.padding(top = 6.dp))
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                ProjectColors.forEach { (key, c) ->
                    Box(
                        Modifier.size(38.dp).clip(CircleShape).background(c).clickable { color = key },
                        contentAlignment = Alignment.Center,
                    ) { if (color == key) Icon(Icons.Default.Check, null, tint = Color.Black.copy(alpha = 0.7f)) }
                }
            }
            Overline(stringResource(R.string.pj_icon), modifier = Modifier.padding(top = 6.dp))
            val tint = projectColor(p.copy(color = color))
            ProjectIcons.chunked(8).forEach { row ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    row.forEach { (key, vector) ->
                        Box(
                            Modifier.size(38.dp).clip(RoundedCornerShape(10.dp))
                                .background(if (icon == key) tint.copy(alpha = 0.25f) else Color.Transparent)
                                .clickable { icon = if (icon == key) null else key },
                            contentAlignment = Alignment.Center,
                        ) { Icon(vector, key, Modifier.size(20.dp), tint = if (icon == key) tint else MaterialTheme.colorScheme.onSurfaceVariant) }
                    }
                }
            }
            Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = { removing = true }) { Text(stringResource(R.string.pj_remove), color = MaterialTheme.colorScheme.error) }
                Spacer(Modifier.weight(1f))
                TextButton(onClick = {
                    state.projectEdit(pc, p.path, name.trim().takeIf { it != p.name }, color.orEmpty().takeIf { it != p.color.orEmpty() }, icon.orEmpty().takeIf { it != p.icon.orEmpty() })
                    onClose()
                }) { Text(stringResource(R.string.ok), fontWeight = FontWeight.SemiBold) }
            }
        }
    }
    if (removing) {
        AlertDialog(
            onDismissRequest = { removing = false },
            title = { Text(stringResource(R.string.pj_remove_title, p.name)) },
            text = { Text(stringResource(R.string.pj_remove_hint)) },
            confirmButton = { TextButton(onClick = { removing = false; state.projectRemove(pc, p.path); onClose() }) { Text(stringResource(R.string.pj_remove)) } },
            dismissButton = { TextButton(onClick = { removing = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

private enum class Adding { Choose, Create, Import, Share, Remote }

/** Where a project is: its folder on the PC, or `SSH · atlas:/home/alex/bots` for one on another machine. */
@Composable
internal fun WhereLine(p: ProjectRec, full: Boolean = false) {
    val remote = p.remote
    if (remote != null) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            val protocol = when {
                remote.startsWith("ftps://") -> "FTPS"
                remote.startsWith("ftp://") -> "FTP"
                remote.startsWith("dav") -> "WebDAV"
                else -> "SSH"
            }
            Text(
                protocol, fontSize = 10.sp, fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.border(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.5f), RoundedCornerShape(5.dp)).padding(horizontal = 5.dp, vertical = 1.dp),
            )
            Spacer(Modifier.width(6.dp))
            Text(remote, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = if (full) 3 else 1, overflow = TextOverflow.Ellipsis)
        }
    } else {
        Text(p.path, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = if (full) 3 else 1, overflow = TextOverflow.Ellipsis)
    }
}

/** "+": a new project in a folder made for it, a folder already there, or a network share. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AddProjectSheet(state: AppState, pc: String, onClose: () -> Unit) {
    var step by remember { mutableStateOf(Adding.Choose) }
    var start by remember { mutableStateOf<String?>(null) }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 20.dp).heightIn(min = 200.dp)) {
            when (step) {
                Adding.Choose -> {
                    Text(stringResource(R.string.pj_add), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(bottom = 14.dp))
                    Choice(Icons.Default.Add, stringResource(R.string.pj_create), stringResource(R.string.pj_create_hint)) { step = Adding.Create }
                    Choice(PoIcons.File, stringResource(R.string.pj_import), stringResource(R.string.pj_import_hint)) { step = Adding.Import }
                    Choice(PoIcons.Remote, stringResource(R.string.pj_remote), stringResource(R.string.pj_remote_hint)) { step = Adding.Remote }
                    Choice(Icons.Default.Lock, stringResource(R.string.pj_share), stringResource(R.string.pj_share_hint)) { step = Adding.Share }
                }
                Adding.Create -> CreateProject(state, pc, onBack = { step = Adding.Choose }, onDone = onClose)
                Adding.Import -> FolderPicker(state, pc, start, stringResource(R.string.pj_import_here), onBack = { step = Adding.Choose }) { path ->
                    state.projectAdd(pc, path, null, create = false, git = false) { onClose() }
                }
                Adding.Share -> ConnectShare(state, pc, onBack = { step = Adding.Choose }) { path ->
                    start = path
                    step = Adding.Import
                }
                Adding.Remote -> ConnectRemote(state, pc, onBack = { step = Adding.Choose }, onShare = { step = Adding.Share }, onDone = onClose)
            }
        }
    }
}

@Composable
private fun Choice(icon: ImageVector, title: String, hint: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 4.dp).clip(RoundedCornerShape(16.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).clickable(onClick = onClick).padding(16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, Modifier.size(24.dp), tint = MaterialTheme.colorScheme.primary)
        Spacer(Modifier.width(14.dp))
        Column {
            Text(title, fontWeight = FontWeight.SemiBold)
            Text(hint, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** A new folder for the project: where (picked among the PC's folders), its name, git or not. */
@Composable
private fun CreateProject(state: AppState, pc: String, onBack: () -> Unit, onDone: () -> Unit) {
    var parent by remember { mutableStateOf<String?>(null) }
    var name by remember { mutableStateOf("") }
    var git by remember { mutableStateOf(true) }
    val where = parent
    if (where == null) {
        FolderPicker(state, pc, null, stringResource(R.string.pj_create_here), onBack = onBack) { parent = it }
        return
    }
    BackHandler { parent = null }
    Text(stringResource(R.string.pj_create), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
    Text(where, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp, bottom = 12.dp))
    OutlinedTextField(name, { name = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.pj_name)) })
    Row(Modifier.fillMaxWidth().padding(top = 8.dp).clickable { git = !git }, verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(R.string.pj_git), Modifier.weight(1f))
        Switch(git, { git = it })
    }
    Row(Modifier.fillMaxWidth().padding(top = 12.dp)) {
        TextButton(onClick = { parent = null }) { Text(stringResource(R.string.back)) }
        Spacer(Modifier.weight(1f))
        TextButton(enabled = name.isNotBlank(), onClick = {
            val path = where.trimEnd('\\', '/') + (if (where.contains('\\')) "\\" else "/") + name.trim()
            state.projectAdd(pc, path, name.trim(), create = true, git = git) { onDone() }
        }) { Text(stringResource(R.string.fork_go), fontWeight = FontWeight.SemiBold) }
    }
}

/** A network share: its address, its user and password if it asks; the PC keeps them if wanted. */
@Composable
private fun ConnectShare(state: AppState, pc: String, onBack: () -> Unit, onConnected: (String) -> Unit) {
    var path by remember { mutableStateOf("\\\\") }
    var user by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var remember by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(false) }
    Text(stringResource(R.string.pj_share), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(bottom = 10.dp))
    OutlinedTextField(path, { path = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.pj_share_path)) })
    OutlinedTextField(user, { user = it }, singleLine = true, modifier = Modifier.fillMaxWidth().padding(top = 6.dp), label = { Text(stringResource(R.string.pj_share_user)) })
    OutlinedTextField(
        password, { password = it }, singleLine = true, modifier = Modifier.fillMaxWidth().padding(top = 6.dp), label = { Text(stringResource(R.string.pj_share_password)) },
        visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
    )
    Row(Modifier.fillMaxWidth().padding(top = 6.dp).clickable { remember = !remember }, verticalAlignment = Alignment.CenterVertically) {
        Checkbox(remember, { remember = it })
        Text(stringResource(R.string.pj_share_remember))
    }
    Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        TextButton(onClick = onBack) { Text(stringResource(R.string.back)) }
        Spacer(Modifier.weight(1f))
        if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        TextButton(enabled = !busy && path.trim().length > 4, onClick = {
            busy = true
            state.shareConnect(pc, path.trim(), user.trim().ifBlank { null }, password.ifBlank { null }, remember, failed = { busy = false }) { busy = false; onConnected(it) }
        }) { Text(stringResource(R.string.connect), fontWeight = FontWeight.SemiBold) }
    }
}

/**
 * The PC's folders, walked by touch: where to start (the user's folders, the drives), then each
 * folder's subfolders; [pick] takes the folder shown.
 */
@Composable
internal fun FolderPicker(
    state: AppState, pc: String, from: String?, pick: String, onBack: () -> Unit, images: Boolean = false, onFile: (String) -> Unit = {},
    remote: uniffi.po_mobile.RemoteSpecRec? = null, onPick: (String) -> Unit,
) {
    var path by remember { mutableStateOf(from) }
    var places by remember { mutableStateOf<List<PlaceRec>?>(null) }
    val trail = remember { mutableListOf<String?>() }
    LaunchedEffect(path) {
        places = null
        if (remote != null) state.remoteBrowse(pc, remote, path) { places = it } else state.browse(pc, path, images) { places = it }
    }
    BackHandler { if (trail.isNotEmpty()) path = trail.removeAt(trail.size - 1) else onBack() }
    Row(verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = { if (trail.isNotEmpty()) path = trail.removeAt(trail.size - 1) else onBack() }) {
            Icon(if (path == null) Icons.AutoMirrored.Filled.ArrowBack else Icons.Default.KeyboardArrowUp, stringResource(R.string.back))
        }
        Text(path ?: stringResource(R.string.pj_this_pc), Modifier.weight(1f), fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
    Box(Modifier.fillMaxWidth().heightIn(min = 160.dp, max = 380.dp)) {
        val list = places
        if (list == null) CircularProgressIndicator(Modifier.align(Alignment.Center).size(24.dp), strokeWidth = 2.dp)
        else if (list.isEmpty()) Text(stringResource(R.string.pj_no_folder), Modifier.align(Alignment.Center), color = MaterialTheme.colorScheme.onSurfaceVariant)
        else LazyColumn {
            items(list, key = { it.path }) { place ->
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable { if (place.file) onFile(place.path) else { trail.add(path); path = place.path } }.padding(vertical = 12.dp, horizontal = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(if (place.file) PoIcons.Image else PoIcons.File, null, Modifier.size(18.dp), tint = if (place.file) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
                    Spacer(Modifier.width(12.dp))
                    Text(place.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
    val here = path
    Box(
        Modifier.fillMaxWidth().padding(top = 10.dp).height(48.dp).clip(RoundedCornerShape(24.dp))
            .background(if (here != null) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHighest)
            .clickable(enabled = here != null) { here?.let(onPick) },
        contentAlignment = Alignment.Center,
    ) {
        Text(pick, color = if (here != null) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant, fontWeight = FontWeight.SemiBold)
    }
}
