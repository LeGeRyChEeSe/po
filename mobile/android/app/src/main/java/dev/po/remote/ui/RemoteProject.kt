package dev.po.remote.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import kotlinx.coroutines.delay
import uniffi.po_mobile.RemoteProbeRec
import uniffi.po_mobile.RemoteSpecRec
import uniffi.po_mobile.RemoteStateRec

/**
 * The protocols offered, Auto first (what the PC finds on the machine). SSH works there (files
 * and commands); SFTP, FTP, FTPS and WebDAV give files only: the session works on a copy.
 * SCP is SSH's own copy, the same as SFTP here; a tunnel is an option of SSH and SFTP.
 */
private val Protocols = listOf("auto", "ssh", "sftp", "ftp", "ftps", "webdav", "smb")

/** Over SSH: a key of the keychain, or a password. */
private fun overSsh(p: String) = p == "auto" || p == "ssh" || p == "sftp"

private fun defaultPort(p: String) = when (p) {
    "ftp", "ftps" -> "21"
    "webdav" -> "443"
    "smb" -> "445"
    else -> "22"
}

@Composable
private fun protocolName(p: String): String = when (p) {
    "auto" -> stringResource(R.string.rm_auto)
    "ssh" -> "SSH"
    "sftp" -> "SFTP"
    "scp" -> "SCP"
    "ftp" -> "FTP"
    "ftps" -> "FTPS"
    "smb" -> "SMB"
    "webdav" -> "WebDAV"
    else -> p
}

/**
 * A folder of another machine as a project: its address (Auto by default: `user@host:path`, an
 * alias of the PC's `~/.ssh/config`), the PC connecting to it. A machine met for the first time
 * shows its key to accept, a password is asked when no key of the PC fits; then its folders are
 * walked to pick the project's.
 */
@Composable
internal fun ConnectRemote(state: AppState, pc: String, onBack: () -> Unit, onShare: () -> Unit, onDone: () -> Unit) {
    var address by remember { mutableStateOf("") }
    var protocol by remember { mutableStateOf("auto") }
    var more by remember { mutableStateOf(false) }
    var user by remember { mutableStateOf("") }
    var port by remember { mutableStateOf("") }
    // The key of Po's keychain (its id), none: the PC's own keys (~/.ssh).
    var keyId by remember { mutableStateOf<String?>(null) }
    // Over SSH: by key or by password.
    var byPassword by remember { mutableStateOf(false) }
    // An identity of Po: its user, key and password, instead of the fields.
    var identity by remember { mutableStateOf<uniffi.po_mobile.IdentityRec?>(null) }
    var jump by remember { mutableStateOf("") }
    var probe by remember { mutableStateOf<RemoteProbeRec?>(null) }
    var probing by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var password by remember { mutableStateOf("") }
    var askPassword by remember { mutableStateOf<String?>(null) }
    var remember by remember { mutableStateOf(false) }
    var trust by remember { mutableStateOf<String?>(null) }
    var keyToAccept by remember { mutableStateOf<RemoteStateRec?>(null) }
    var changed by remember { mutableStateOf<RemoteStateRec?>(null) }
    var connected by remember { mutableStateOf<RemoteStateRec?>(null) }

    // The PC's `~/.ssh/config` aliases, offered while nothing is typed.
    var aliases by remember { mutableStateOf<List<String>>(emptyList()) }
    LaunchedEffect(Unit) { state.remoteProbe(pc, "") { aliases = it?.aliases.orEmpty() } }
    // What the PC reads of the address, once the user stops typing.
    LaunchedEffect(address) {
        probe = null
        if (address.trim().length < 3) return@LaunchedEffect
        delay(700)
        probing = true
        state.remoteProbe(pc, address.trim()) { probe = it; probing = false }
    }

    fun spec(path: String? = null) = RemoteSpecRec(
        address = address.trim(),
        protocol = protocol,
        identity = identity?.id,
        user = if (identity != null) null else user.trim().ifBlank { null },
        port = port.trim().toUShortOrNull(),
        path = path,
        key = if (identity == null && overSsh(protocol) && !byPassword) keyId?.let { "keychain:$it" } else null,
        jump = if (overSsh(protocol)) jump.trim().ifBlank { null } else null,
    )

    fun connect(path: String? = null, add: Boolean = false) {
        busy = true
        val secret = password.ifBlank { null }
        state.remoteConnect(pc, spec(path), secret, remember, trust, add, null, failed = { busy = false }) { result ->
            busy = false
            when (result.status) {
                "ok" -> if (add) onDone() else { askPassword = null; connected = result }
                "key" -> keyToAccept = result
                "changed" -> changed = result
                "secret" -> askPassword = result.host
                "refused" -> { password = ""; askPassword = result.host }
            }
        }
    }

    val ready = connected
    if (ready != null) {
        BackHandler { connected = null }
        Text(ready.system ?: ready.host, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(bottom = 4.dp))
        FolderPicker(state, pc, ready.root, stringResource(R.string.rm_add_here), onBack = { connected = null }, remote = spec()) { path ->
            connect(path, add = true)
        }
        return
    }

    BackHandler(onBack = onBack)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(stringResource(R.string.pj_remote), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
        Text(stringResource(R.string.rm_intro), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        OutlinedTextField(
            address, { address = it }, singleLine = true, modifier = Modifier.fillMaxWidth(),
            label = { Text(stringResource(R.string.rm_address)) }, placeholder = { Text("alex@192.168.1.20:~/projet") },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
        )
        // The PC's `~/.ssh/config` aliases, one touch away.
        if (address.isBlank() && aliases.isNotEmpty()) Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            aliases.forEach { alias -> Pill(alias, false) { address = alias } }
        }
        ProbeLine(probe, probing)
        Text(stringResource(R.string.rm_protocol), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Protocols.forEach { p -> Pill(protocolName(p), protocol == p) { protocol = p } }
        }
        // What each protocol does, in one line.
        Text(
            stringResource(when (protocol) {
                "auto" -> R.string.rm_what_auto
                "ssh" -> R.string.rm_what_ssh
                "sftp" -> R.string.rm_what_sftp
                "smb" -> R.string.rm_smb_hint
                else -> R.string.rm_copied
            }),
            fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (protocol != "smb") IdentityChooser(state, pc, identity?.id) { identity = it }
        val own = identity == null
        if (protocol != "smb") {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (own) OutlinedTextField(user, { user = it }, singleLine = true, modifier = Modifier.weight(1f), label = { Text(stringResource(R.string.pj_share_user)) }, placeholder = { probe?.user?.let { Text(it) } })
                OutlinedTextField(port, { port = it.filter(Char::isDigit).take(5) }, singleLine = true, modifier = Modifier.width(96.dp), label = { Text(stringResource(R.string.rm_port)) },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), placeholder = { Text(defaultPort(protocol)) })
            }
        }
        if (own && overSsh(protocol)) {
            // By key (Po's keychain or the PC's own) or by password: SSH and SFTP take both.
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Pill(stringResource(R.string.rm_by_key), !byPassword) { byPassword = false }
                Pill(stringResource(R.string.rm_by_password), byPassword) { byPassword = true }
            }
            if (!byPassword) KeyChooser(state, pc, keyId) { keyId = it }
        }
        // FTP, FTPS, WebDAV take a password only (no private keys there); SSH when chosen.
        if (own && (protocol == "ftp" || protocol == "ftps" || protocol == "webdav" || (overSsh(protocol) && byPassword))) {
            OutlinedTextField(
                password, { password = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.rm_password)) },
                visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
            )
            Row(Modifier.fillMaxWidth().clickable { remember = !remember }, verticalAlignment = Alignment.CenterVertically) {
                Checkbox(remember, { remember = it })
                Text(stringResource(R.string.rm_remember), fontSize = 13.sp)
            }
        }
        if (overSsh(protocol)) {
            Text(
                if (more) stringResource(R.string.rm_less) else stringResource(R.string.rm_more), color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold, fontSize = 13.sp,
                modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { more = !more }.padding(vertical = 6.dp),
            )
            if (more) {
                OutlinedTextField(jump, { jump = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.rm_jump_host)) }, placeholder = { Text(probe?.jump ?: "user@passerelle") })
            }
        }
        val asking = askPassword?.takeIf { !(protocol == "ftp" || protocol == "ftps" || protocol == "webdav" || (overSsh(protocol) && byPassword)) }
        if (asking != null) {
            Text(stringResource(R.string.rm_password_for, asking), fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            OutlinedTextField(
                password, { password = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.rm_password)) },
                visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
            )
            Row(Modifier.fillMaxWidth().clickable { remember = !remember }, verticalAlignment = Alignment.CenterVertically) {
                Checkbox(remember, { remember = it })
                Text(stringResource(R.string.rm_remember), fontSize = 13.sp)
            }
        }
        Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onBack) { Text(stringResource(R.string.back)) }
            Spacer(Modifier.weight(1f))
            if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            TextButton(enabled = !busy && address.isNotBlank() && (asking == null || password.isNotBlank()), onClick = {
                if (protocol == "smb") onShare() else connect()
            }) { Text(stringResource(R.string.connect), fontWeight = FontWeight.SemiBold) }
        }
    }

    keyToAccept?.let { k ->
        AlertDialog(
            onDismissRequest = { keyToAccept = null },
            title = { Text(stringResource(R.string.rm_new_machine)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.rm_new_machine_text, k.host))
                    Text(k.algorithm, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(k.fingerprint, fontFamily = FontFamily.Monospace, fontSize = 12.sp)
                    Text(stringResource(R.string.rm_compare), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            },
            confirmButton = { TextButton(onClick = { trust = k.fingerprint; keyToAccept = null; connect() }) { Text(stringResource(R.string.rm_accept)) } },
            dismissButton = { TextButton(onClick = { keyToAccept = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    changed?.let { c ->
        AlertDialog(
            onDismissRequest = { changed = null },
            title = { Text(stringResource(R.string.rm_changed), color = MaterialTheme.colorScheme.error) },
            text = { Text(stringResource(R.string.rm_changed_text, c.host, c.fingerprint)) },
            confirmButton = { TextButton(onClick = { changed = null }) { Text(stringResource(R.string.close)) } },
        )
    }
}

/** What the PC found: `SSH · dropbear_2022.83 · atlas → 192.168.1.2`. */
@Composable
private fun ProbeLine(probe: RemoteProbeRec?, probing: Boolean) {
    val text = when {
        probing -> stringResource(R.string.rm_probing)
        probe == null -> return
        probe.error != null -> probe.error!!
        else -> buildList {
            val found = probe.protocols.firstOrNull()
            add(if (found != null) found.uppercase() else stringResource(R.string.rm_nothing_found))
            probe.ssh?.removePrefix("SSH-2.0-")?.let { add(it) }
            val who = (probe.user?.let { "$it@" } ?: "") + probe.host
            add(if (probe.alias != null) "${probe.alias} → $who" else who)
            if (probe.jump != null) add(stringResource(R.string.rm_through, probe.jump!!))
        }.joinToString(" · ")
    }
    Text(
        text, fontSize = 12.sp, color = if (probe?.error != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
        modifier = Modifier.clip(RoundedCornerShape(8.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).padding(horizontal = 10.dp, vertical = 6.dp),
    )
}

@Composable
private fun Pill(text: String, on: Boolean, onClick: () -> Unit) {
    val color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
    Text(
        text, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal,
        color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
        modifier = Modifier.clip(RoundedCornerShape(14.dp)).border(1.dp, color, RoundedCornerShape(14.dp))
            .background(if (on) MaterialTheme.colorScheme.primary.copy(alpha = 0.12f) else MaterialTheme.colorScheme.surface)
            .clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 7.dp),
    )
}
