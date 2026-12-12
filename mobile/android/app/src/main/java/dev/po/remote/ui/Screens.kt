package dev.po.remote.ui

import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import uniffi.po_mobile.InputRec
import uniffi.po_mobile.LoadingRec

import dev.po.remote.AppLanguage

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.ui.draw.clip
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.BuildConfig
import dev.po.remote.R
import dev.po.remote.Screen
import uniffi.po_mobile.LinkState
import uniffi.po_mobile.PcInfo
import uniffi.po_mobile.SessionRec

@Composable
fun App(state: AppState) {
    // Nothing pops up over the screen: what the app has to say passes in a thin line at the top,
    // and goes by itself.
    val snackbar = remember { SnackbarHostState() }
    LaunchedEffect(state.error) {
        if (state.error != null) {
            kotlinx.coroutines.delay(6000)
            state.error = null
        }
    }
    LaunchedEffect(state.toast) {
        if (state.toast != null) {
            kotlinx.coroutines.delay(3500)
            state.toast = null
        }
    }
    // A swipe to the right, from anywhere, opens the side menu; to the left, the page's own panel.
    val edgeAction = remember { androidx.compose.runtime.mutableStateOf<(() -> Unit)?>(null) }
    val swipes = state.screen != Screen.SignIn && !state.menuOpen
    Box(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)
            .sideSwipes(swipes, toRight = { state.menuOpen = true }, toLeft = { edgeAction.value?.invoke() }),
    ) {
        if (swipes) EdgeStrips()
        androidx.compose.runtime.CompositionLocalProvider(LocalOpenMenu provides { state.menuOpen = true }, LocalEdgeAction provides edgeAction) {
        when (val screen = state.screen) {
            Screen.SignIn -> SignInScreen(state, snackbar)
            Screen.Home -> CockpitScreen(state)
            Screen.Projects -> ProjectsScreen(state)
            is Screen.Project -> ProjectScreen(state, screen, snackbar)
            is Screen.Conversation -> ConversationScreen(state, screen, snackbar)
            Screen.Settings -> SettingsScreen(state, snackbar)
            Screen.Studio -> StudioScreen(state)
            Screen.Benches -> BenchesScreen(state)
            is Screen.Optimize -> OptimizeScreen(state, screen)
            is Screen.Optimizations -> OptimizationsScreen(state, screen.pc)
            Screen.Labs -> LabsPage(state)
            Screen.Pc -> PcPage(state)
            is Screen.Engine -> EnginePage(state, screen.kind)
            Screen.Welcome -> WelcomeScreen(state)
        }
        }
        // The side menu, over every page but the sign-in: from any page to any other.
        if (state.screen != Screen.SignIn) {
            // Composed only while open: added after the page's own, it takes Back first.
            if (state.menuOpen) androidx.activity.compose.BackHandler { state.menuOpen = false }
            SideMenu(state, state.menuOpen, onClose = { state.menuOpen = false }, onLabs = { state.menuOpen = false; state.go(Screen.Labs) })
        }
        (state.error ?: state.toast)?.let { text ->
            val warn = state.error != null
            Surface(
                Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(top = 60.dp, start = 24.dp, end = 24.dp).clickable { state.error = null; state.toast = null },
                shape = CircleShape,
                color = if (warn) MaterialTheme.colorScheme.errorContainer else MaterialTheme.colorScheme.secondaryContainer,
                shadowElevation = 2.dp,
            ) {
                Text(text, Modifier.padding(horizontal = 14.dp, vertical = 6.dp), style = MaterialTheme.typography.labelLarge, maxLines = 2, overflow = TextOverflow.Ellipsis, color = if (warn) MaterialTheme.colorScheme.onErrorContainer else MaterialTheme.colorScheme.onSecondaryContainer)
            }
        }
        state.busyText?.let { text ->
            Surface(Modifier.align(Alignment.BottomCenter).padding(bottom = 96.dp), shape = MaterialTheme.shapes.large, tonalElevation = 6.dp, shadowElevation = 6.dp) {
                Row(Modifier.padding(horizontal = 18.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    Spacer(Modifier.width(12.dp))
                    Text(text)
                }
            }
        }
        if (state.modelSheetOpen) {
            ModelSheet(state, state.status?.pinned, state.status?.models ?: emptyList()) {
                state.modelSheetOpen = false
            }
        }

    }
}

@Composable
private fun SignInScreen(state: AppState, snackbar: SnackbarHostState) {
    val context = LocalContext.current
    Scaffold(snackbarHost = { SnackbarHost(snackbar) }) { padding ->
        Column(
            Modifier.fillMaxSize().padding(padding).verticalScroll(rememberScrollState()).padding(28.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Mascot(120.dp)
            Spacer(Modifier.height(20.dp))
            Text(stringResource(R.string.welcome_title), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
            Spacer(Modifier.height(10.dp))
            Text(stringResource(R.string.welcome_text), textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.height(28.dp))
            val code = state.signIn
            if (code == null) {
                Button(onClick = { state.beginSignIn() }, enabled = state.busyText == null) { Text(stringResource(R.string.sign_in)) }
            } else {
                Card(shape = CardShape, colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer)) {
                    Column(Modifier.padding(20.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(stringResource(R.string.sign_in_code))
                        Spacer(Modifier.height(8.dp))
                        Text(code.code, fontSize = 30.sp, fontWeight = FontWeight.Bold, letterSpacing = 3.sp)
                        Spacer(Modifier.height(12.dp))
                        Button(onClick = { copyAndOpen(context, code.code, code.url) }) { Text(stringResource(R.string.sign_in_open)) }
                        Spacer(Modifier.height(8.dp))
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.sign_in_waiting), style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
            Spacer(Modifier.height(20.dp))
            Text(stringResource(R.string.sign_in_note), style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
            TextButton(onClick = { state.go(Screen.Settings) }) { Text(stringResource(R.string.settings)) }
        }
    }
}

private fun copyAndOpen(context: Context, code: String, url: String) {
    val clipboard = context.getSystemService(android.content.ClipboardManager::class.java)
    clipboard?.setPrimaryClip(android.content.ClipData.newPlainText("code", code))
    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
}

@Composable
fun Badge(text: String, color: Color) {
    Surface(shape = CircleShape, color = color.copy(alpha = 0.16f)) {
        Text(text, Modifier.padding(horizontal = 8.dp, vertical = 2.dp), color = color, style = MaterialTheme.typography.labelSmall)
    }
}

@Composable
fun Empty(text: String) {
    Column(Modifier.fillMaxWidth().padding(top = 60.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Mascot(80.dp)
        Spacer(Modifier.height(14.dp))
        Text(text, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/** Something is on its way: a spinner, and what it is. */
@Composable
fun Waiting(text: String) {
    Column(Modifier.fillMaxWidth().padding(top = 80.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        CircularProgressIndicator(Modifier.size(38.dp), strokeWidth = 3.dp)
        Spacer(Modifier.height(14.dp))
        Text(text, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/** A newer app is out: what it is, and the button that installs it (with its download). */
@Composable
internal fun UpdateCard(state: AppState, version: String) {
    Card(shape = CardShape, colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer)) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.update_available, version), style = MaterialTheme.typography.titleSmall)
            val progress = state.updateProgress
            if (progress != null) {
                LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth())
                Text(stringResource(R.string.update_downloading), style = MaterialTheme.typography.bodySmall)
            } else {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = { state.installAppUpdate() }) { Text(stringResource(R.string.update_install)) }
                    TextButton(onClick = { state.appUpdate = null }) { Text(stringResource(R.string.update_later)) }
                }
            }
        }
    }
}

@Composable
fun Hint(text: String) {
    Card(shape = CardShape, colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer)) {
        Text(text, Modifier.padding(14.dp), style = MaterialTheme.typography.bodyMedium)
    }
}

fun ago(seconds: ULong): String {
    val delta = (System.currentTimeMillis() / 1000 - seconds.toLong()).coerceAtLeast(0)
    return when {
        delta < 60 -> "< 1 min"
        delta < 3600 -> "${delta / 60} min"
        delta < 86400 -> "${delta / 3600} h"
        else -> "${delta / 86400} j"
    }
}

/** Sessions of the last days first; the older ones folded, at hand. */
private const val RECENT = 8

/** A moment the PC saved (RFC 3339, UTC), as the phone's clock shows it. */
internal fun localTime(saved: String): String = runCatching {
    java.time.OffsetDateTime.parse(saved).atZoneSameInstant(java.time.ZoneId.systemDefault())
        .format(java.time.format.DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm"))
}.getOrElse { saved.take(16).replace('T', ' ') }

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
private fun ProjectScreen(state: AppState, screen: Screen.Project, snackbar: SnackbarHostState) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var older by remember { mutableStateOf(false) }
    var forgetting by remember { mutableStateOf<SessionRec?>(null) }
    LaunchedEffect(screen.pc, screen.path) {
        state.loadSessions(screen.pc, screen.path)
        // The badges and the loading banner follow what happens on the PC.
        while (true) {
            kotlinx.coroutines.delay(5000)
            if (!lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) continue
            state.refreshProjects(screen.pc)
            state.refreshSessions(screen.pc, screen.path)
        }
    }
    // The project as the projects page shows it: its colour on every card, its background behind.
    val project = state.projects[screen.pc]?.firstOrNull { it.path == screen.path }
    val edge = project?.let { projectColor(it) } ?: MaterialTheme.colorScheme.outlineVariant
    val backdrop = project?.background
    if (backdrop != null) SessionBackdrop(state, screen.pc, backdrop)
    Scaffold(
        snackbarHost = { SnackbarHost(snackbar) },
        containerColor = if (backdrop != null) Color.Transparent else MaterialTheme.colorScheme.background,
        topBar = {
            Column(Modifier.statusBarsPadding()) {
                PageTop(screen.name, onBack = { state.back() }) {
                    IconButton(onClick = { state.openHardware(screen.pc) }) { Icon(PoIcons.Hardware, stringResource(R.string.hardware_title)) }
                    IconButton(onClick = { state.loadSessions(screen.pc, screen.path) }) { Icon(Icons.Default.Refresh, stringResource(R.string.refresh)) }
                    IconButton(onClick = { state.go(Screen.Settings) }) { Icon(Icons.Default.Settings, stringResource(R.string.settings)) }
                }
                state.globalLoading?.let { loading ->
                    ModelLoadingBanner(
                        loading = loading,
                        onCancel = {
                            state.unloadModel()
                        },
                        onClick = { state.openModelSheet() }
                    )
                }
            }
        },
        floatingActionButton = {
            // The cockpit's button: the same colour, the same place.
            ExtendedFloatingActionButton(
                onClick = { state.newSession(screen.pc, screen.path) },
                icon = { Icon(Icons.Default.Add, null) },
                text = { Text(stringResource(R.string.new_session), fontWeight = FontWeight.SemiBold) },
                containerColor = MaterialTheme.colorScheme.primary,
                contentColor = MaterialTheme.colorScheme.onPrimary,
            )
        },
    ) { padding ->
        val all = state.sessions.filter { it.project.replace('\\', '/').equals(screen.path.replace('\\', '/'), ignoreCase = true) }
        val live = all.filter { it.live }
        val saved = all.filter { !it.live }
        val recent = saved.take(RECENT)
        val rest = saved.drop(RECENT)
        LazyColumn(Modifier.fillMaxSize().padding(padding), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 96.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            // Where it is: its badge, its folder (on another machine, named as it is there).
            item {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(bottom = 4.dp)) {
                    if (project != null) {
                        ProjectBadge(state, screen.pc, project, 36)
                        Spacer(Modifier.width(12.dp))
                    }
                    Text(project?.remote ?: screen.path, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
            }
            if (state.sessionsLoading && all.isEmpty()) {
                item { Waiting(stringResource(R.string.loading_sessions)) }
            } else if (all.isEmpty()) {
                item { Empty(stringResource(R.string.no_session)) }
            }
            if (live.isNotEmpty()) {
                item { Section(stringResource(R.string.sessions_open)) }
                items(live, key = { it.key }) { s -> SessionRow(s, edge, onLong = null) { state.openSaved(screen.pc, s) } }
            }
            if (recent.isNotEmpty()) {
                item { Section(stringResource(R.string.sessions_recent)) }
                items(recent, key = { it.key }) { s -> SessionRow(s, edge, onLong = { forgetting = s }) { state.openSaved(screen.pc, s) } }
            }
            if (rest.isNotEmpty()) {
                item {
                    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable { older = !older }.padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                        Overline(stringResource(R.string.sessions_older, rest.size), modifier = Modifier.weight(1f))
                        Icon(Icons.Default.KeyboardArrowDown, null, Modifier.rotate(if (older) 180f else 0f))
                    }
                }
                if (older) items(rest, key = { it.key }) { s -> SessionRow(s, edge, onLong = { forgetting = s }) { state.openSaved(screen.pc, s) } }
            }
            if (saved.isNotEmpty()) item { Text(stringResource(R.string.sessions_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp)) }
        }
    }
    forgetting?.let { s ->
        AlertDialog(
            onDismissRequest = { forgetting = null },
            title = { Text(stringResource(R.string.forget_title)) },
            text = { Text(stringResource(R.string.forget_text, s.title.ifBlank { stringResource(R.string.untitled) })) },
            confirmButton = { Button(onClick = { forgetting = null; state.forget(screen.pc, s) }) { Text(stringResource(R.string.forget)) } },
            dismissButton = { TextButton(onClick = { forgetting = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun Section(text: String) {
    Overline(text, modifier = Modifier.padding(top = 10.dp, bottom = 2.dp))
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionRow(s: SessionRec, edge: Color, onLong: (() -> Unit)?, onClick: () -> Unit) {
    CutCard(edge, onClick = onClick, onLongClick = onLong) {
        // The title over the full width, its state below it, then the details on one line: a
        // badge beside the title squeezed both into wrapping.
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(s.title.ifBlank { stringResource(R.string.untitled) }, fontWeight = FontWeight.Medium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            when {
                s.loading -> Badge(stringResource(R.string.loading_model), Tone.Running.color())
                s.busy -> Badge(stringResource(R.string.working), Tone.Running.color())
                s.live && s.headless -> Badge(stringResource(R.string.from_phone), MaterialTheme.colorScheme.primary)
                s.live -> Badge(stringResource(R.string.in_terminal), MaterialTheme.colorScheme.secondary)
            }
            val detail = listOfNotNull(
                s.model.takeIf { it.isNotBlank() },
                pluralStringResource(R.plurals.exchanges, s.exchanges.toInt(), s.exchanges.toInt()),
                localTime(s.updated).takeIf { it.isNotBlank() },
            ).joinToString(" · ")
            Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SettingsScreen(state: AppState, snackbar: SnackbarHostState) {
    val context = LocalContext.current
    val prefs = remember { context.getSharedPreferences("po", Context.MODE_PRIVATE) }
    var api by remember { mutableStateOf(prefs.getString("github_api", "") ?: "") }
    var web by remember { mutableStateOf(prefs.getString("github_web", "") ?: "") }
    Scaffold(
        snackbarHost = { SnackbarHost(snackbar) },
        topBar = {
            Column {
                TopAppBar(
                    title = { Text(stringResource(R.string.settings)) },
                    navigationIcon = { MenuButton() },
                )
                state.globalLoading?.let { loading ->
                    ModelLoadingBanner(
                        loading = loading,
                        onCancel = {
                            state.unloadModel()
                        },
                        onClick = { state.openModelSheet() }
                    )
                }
            }
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).verticalScroll(rememberScrollState()).padding(20.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            // The first start, gone through again at will.
            ActionPill(stringResource(R.string.wl_again)) { state.go(Screen.Welcome) }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(PoIcons.Palette, null, tint = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.theme), style = MaterialTheme.typography.titleMedium)
            }
            AppTheme.entries.forEach { theme ->
                ThemeRow(theme, selected = state.theme == theme) { state.chooseTheme(theme) }
            }
            ToneLegend()
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Appearance.entries.forEach { a ->
                    val on = state.appearance == a
                    Surface(
                        Modifier.clip(CircleShape).clickable { state.chooseAppearance(a) },
                        shape = CircleShape,
                        color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceVariant,
                    ) {
                        Text(stringResource(a.label), Modifier.padding(horizontal = 14.dp, vertical = 8.dp), color = if (on) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface)
                    }
                }
            }
            Text(stringResource(R.string.theme_note), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)

            HorizontalDivider()
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Default.Settings, null, tint = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.verbosity), style = MaterialTheme.typography.titleMedium)
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Verbosity.entries.forEach { v ->
                    val on = state.verbosity == v
                    Surface(
                        Modifier.clip(CircleShape).clickable { state.chooseVerbosity(v) },
                        shape = CircleShape,
                        color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceVariant,
                    ) {
                        Text(stringResource(v.label), Modifier.padding(horizontal = 14.dp, vertical = 8.dp), color = if (on) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface)
                    }
                }
            }
            Text(stringResource(state.verbosity.hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)

            HorizontalDivider()
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(PoIcons.Language, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.language_title), style = MaterialTheme.typography.titleMedium)
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                AppLanguage.entries.forEach { lang ->
                    val on = state.language == lang
                    Surface(
                        Modifier.clip(CircleShape).clickable { state.chooseLanguage(lang) },
                        shape = CircleShape,
                        color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceVariant,
                    ) {
                        Text(stringResource(lang.resName), Modifier.padding(horizontal = 14.dp, vertical = 8.dp), color = if (on) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface)
                    }
                }
            }
            Text(stringResource(R.string.language_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            HorizontalDivider()
            Text(stringResource(R.string.account), style = MaterialTheme.typography.titleMedium)
            Text(state.account ?: stringResource(R.string.not_signed_in))
            if (state.account != null) {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedButton(onClick = { state.signOut() }) { Text(stringResource(R.string.sign_out)) }
                    OutlinedButton(onClick = { state.signOut(); state.beginSignIn() }) { Text(stringResource(R.string.switch_account)) }
                }
                Text(stringResource(R.string.sign_out_note), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (BuildConfig.DEBUG) {
                HorizontalDivider()
                Text(stringResource(R.string.this_phone), style = MaterialTheme.typography.titleMedium)
                Text(dev.po.remote.PoApp.instance.core.deviceId(), style = Mono)
                Text(stringResource(R.string.debug_github), style = MaterialTheme.typography.titleMedium)
                OutlinedTextField(api, { api = it }, Modifier.fillMaxWidth(), label = { Text("API") }, placeholder = { Text("http://10.0.2.2:18998") })
                OutlinedTextField(web, { web = it }, Modifier.fillMaxWidth(), label = { Text("Web") }, placeholder = { Text("http://10.0.2.2:18998") })
                Button(onClick = {
                    prefs.edit().putString("github_api", api.trim()).putString("github_web", web.trim()).apply()
                    state.toast = context.getString(R.string.restart_to_apply)
                }) { Text(stringResource(R.string.save)) }
            }
            Spacer(Modifier.height(8.dp))
            Text("Po ${BuildConfig.VERSION_NAME}", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** A theme to choose, shown in its own colors. */
@Composable
private fun ThemeRow(theme: AppTheme, selected: Boolean, onClick: () -> Unit) {
    PoTheme(theme, dev.po.remote.PoApp.instance.state.appearance) {
        val shape = CardShape
        Surface(
            Modifier.fillMaxWidth().clip(shape).border(if (selected) 2.dp else 1.dp, if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline, shape).clickable(onClick = onClick),
            shape = shape,
            color = MaterialTheme.colorScheme.background,
        ) {
            Row(Modifier.padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                listOf(MaterialTheme.colorScheme.primary, LocalPo.current.work, MaterialTheme.colorScheme.tertiary, LocalPo.current.link).forEach { c ->
                    Box(Modifier.size(18.dp).clip(CircleShape).background(c).border(1.dp, MaterialTheme.colorScheme.outline, CircleShape))
                    Spacer(Modifier.width(4.dp))
                }
                Spacer(Modifier.width(8.dp))
                Text(stringResource(theme.label), Modifier.weight(1f), color = MaterialTheme.colorScheme.onBackground, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal)
                if (selected) Icon(Icons.Default.Check, null, tint = MaterialTheme.colorScheme.primary)
            }
        }
    }
}

@Composable
fun ModelLoadingBanner(
    loading: LoadingRec,
    onCancel: () -> Unit,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier
            .fillMaxWidth()
            .clickable { onClick() },
        color = Tone.Running.color().copy(alpha = 0.12f),
        border = BorderStroke(1.dp, Tone.Running.color().copy(alpha = 0.35f))
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 7.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            CircularProgressIndicator(
                modifier = Modifier.size(14.dp),
                strokeWidth = 2.dp,
                color = Tone.Running.color()
            )
            Spacer(Modifier.width(10.dp))
            val detail = listOfNotNull(
                stringResource(if (loading.stopping) R.string.stopping_model else R.string.loading_model),
                loading.model.takeIf { it.isNotBlank() },
                loading.stage.takeIf { it.isNotBlank() }
            ).joinToString(" · ")
            Text(
                text = detail,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
                color = Tone.Running.color(),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f)
            )
            // A stop is not cancelled: it is over in a moment.
            if (!loading.stopping) {
            Spacer(Modifier.width(8.dp))
            Surface(
                shape = CircleShape,
                color = Tone.Running.color().copy(alpha = 0.2f),
                modifier = Modifier.size(26.dp).clickable { onCancel() }
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        Icons.Default.Close,
                        contentDescription = stringResource(R.string.cancel),
                        modifier = Modifier.size(14.dp),
                        tint = Tone.Running.color()
                    )
                }
            }
            }
        }
    }
}

/** The color code the whole app keeps for where a thing stands (see [Tone]), the same in every theme. */
@Composable
private fun ToneLegend() {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(stringResource(R.string.tone_title), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        listOf(
            Tone.Done to R.string.tone_done,
            Tone.Attention to R.string.tone_attention,
            Tone.Todo to R.string.tone_todo,
            Tone.Broken to R.string.tone_broken,
            Tone.Running to R.string.tone_running,
        ).forEach { (tone, label) ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(12.dp).clip(CircleShape).background(tone.color()))
                Spacer(Modifier.width(10.dp))
                Text(stringResource(label), style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}
