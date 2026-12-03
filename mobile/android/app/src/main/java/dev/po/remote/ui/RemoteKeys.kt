package dev.po.remote.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.KeyRec
import uniffi.po_mobile.PlaceRec

/** A key being imported: its text (from the phone) or its file (on the PC), and its name. */
private data class Pending(val label: String, val text: String?, val path: String?, val wrong: Boolean = false)

/**
 * The key a connection uses, picked from Po's keychain on the PC (as Termius does): the keys
 * already kept, one touch each; a new one imported from the phone or from a folder of the PC
 * (`~/.ssh` first), its passphrase asked when it is encrypted. "The PC's keys" leaves Po to
 * try those of `~/.ssh` and of `~/.ssh/config`.
 */
@Composable
internal fun KeyChooser(state: AppState, pc: String, chosen: String?, noneLabel: String? = null, onChoose: (String?) -> Unit) {
    val context = LocalContext.current
    var keys by remember { mutableStateOf<List<KeyRec>>(emptyList()) }
    var pending by remember { mutableStateOf<Pending?>(null) }
    var browsing by remember { mutableStateOf(false) }
    var managing by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun reload() = state.keys(pc) { keys = it }
    LaunchedEffect(pc) { reload() }

    fun tryImport(p: Pending, passphrase: String?) {
        busy = true
        error = null
        state.keyImport(pc, p.label, p.text, p.path, passphrase) { result ->
            busy = false
            when {
                result == null -> error = context.getString(R.string.rk_not_a_key)
                result.key != null -> { pending = null; reload(); onChoose(result.key!!.id) }
                result.need == "passphrase" -> pending = p
                result.need == "wrong" -> pending = p.copy(wrong = true)
            }
        }
    }

    // A private key file of the phone (Downloads, a password manager's export…).
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        val text = runCatching {
            context.contentResolver.openInputStream(uri)?.use { s -> s.readBytes().takeIf { it.size < 64 * 1024 }?.decodeToString() }
        }.getOrNull()
        if (text == null) { error = context.getString(R.string.rk_not_a_key); return@rememberLauncherForActivityResult }
        tryImport(Pending(displayName(context, uri) ?: "key", text, null), null)
    }

    Text(stringResource(R.string.rk_key), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        KeyPill(noneLabel ?: stringResource(R.string.rk_pc_keys), chosen == null) { onChoose(null) }
        keys.forEach { k -> KeyPill("${k.label} · ${k.kind}", chosen == k.id) { onChoose(k.id) } }
    }
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        KeyPill("+ " + stringResource(R.string.rk_from_phone), false) { pick.launch(arrayOf("*/*")) }
        KeyPill("+ " + stringResource(R.string.rk_from_pc), false) { browsing = true }
        if (keys.isNotEmpty()) KeyPill(stringResource(R.string.rk_manage), false) { managing = true }
    }
    if (busy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
    error?.let { Text(it, fontSize = 12.sp, color = MaterialTheme.colorScheme.error) }

    pending?.let { p -> PassphraseDialog(p.label, p.wrong, onCancel = { pending = null }) { pass -> tryImport(p, pass) } }
    if (browsing) PcKeyBrowser(state, pc, onClose = { browsing = false }) { path, name ->
        browsing = false
        tryImport(Pending(name, null, path), null)
    }
    if (managing) KeychainSheet(state, pc, keys, onClose = { managing = false }) { removed ->
        if (removed == chosen) onChoose(null)
        reload()
    }
}

private fun displayName(context: Context, uri: Uri): String? = runCatching {
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c -> if (c.moveToFirst()) c.getString(0) else null }
}.getOrNull()

/** The passphrase of an encrypted key: kept by Po on the PC (Windows Credential Manager). */
@Composable
private fun PassphraseDialog(label: String, wrong: Boolean, onCancel: () -> Unit, onGive: (String) -> Unit) {
    var pass by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(stringResource(R.string.rk_passphrase_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(stringResource(R.string.rk_passphrase_text, label), fontSize = 13.sp)
                OutlinedTextField(
                    pass, { pass = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), isError = wrong,
                    label = { Text(stringResource(R.string.rk_passphrase)) },
                    supportingText = { if (wrong) Text(stringResource(R.string.rk_wrong)) },
                    visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                )
                Text(stringResource(R.string.rk_passphrase_kept), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        },
        confirmButton = { TextButton(enabled = pass.isNotEmpty(), onClick = { onGive(pass) }) { Text(stringResource(R.string.rk_unlock)) } },
        dismissButton = { TextButton(onClick = onCancel) { Text(stringResource(R.string.cancel)) } },
    )
}

/** The PC's folders, `~/.ssh` first, and the files there that may be private keys. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PcKeyBrowser(state: AppState, pc: String, onClose: () -> Unit, onPick: (String, String) -> Unit) {
    var path by remember { mutableStateOf<String?>(null) }
    var places by remember { mutableStateOf<List<PlaceRec>?>(null) }
    LaunchedEffect(path) { places = null; state.browseKeys(pc, path) { places = it } }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 16.dp)) {
            Text(stringResource(R.string.rk_pc_title), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            val here = places?.firstOrNull { it.name == ".." }?.let { parent -> path ?: "~/.ssh" } ?: (path ?: "~/.ssh")
            Text(here, fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(stringResource(R.string.rk_pc_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 6.dp))
            val list = places
            if (list == null) CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
            else LazyColumn(Modifier.heightIn(max = 460.dp)) {
                items(list, key = { it.path + it.name }) { place ->
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp))
                            .clickable { if (place.file) onPick(place.path, place.name) else path = place.path }
                            .padding(vertical = 11.dp, horizontal = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(if (place.file) "⚿" else if (place.name == "..") "↑" else "▸", modifier = Modifier.width(26.dp), color = MaterialTheme.colorScheme.primary)
                        Text(place.name, fontWeight = if (place.file) FontWeight.SemiBold else FontWeight.Normal, fontFamily = if (place.file) FontFamily.Monospace else FontFamily.Default)
                    }
                }
            }
        }
    }
}

/** Po's keychain: each key's name, type and fingerprint; its public key copied; removed. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun KeychainSheet(state: AppState, pc: String, keys: List<KeyRec>, onClose: () -> Unit, onRemoved: (String) -> Unit) {
    val context = LocalContext.current
    var removing by remember { mutableStateOf<KeyRec?>(null) }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 16.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.rk_keychain), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            Text(stringResource(R.string.rk_keychain_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            keys.forEach { k ->
                CutCard(MaterialTheme.colorScheme.outlineVariant) {
                    Text((if (k.encrypted) "🔒 " else "") + k.label, fontWeight = FontWeight.SemiBold)
                    Text(k.kind, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(k.fingerprint, fontFamily = FontFamily.Monospace, fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        KeyPill(stringResource(R.string.rk_copy_public), false) {
                            (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText("public key", k.public))
                            state.toast = context.getString(R.string.rk_copied)
                        }
                        KeyPill(stringResource(R.string.rk_remove), false) { removing = k }
                    }
                }
            }
        }
    }
    removing?.let { k ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text(stringResource(R.string.rk_remove_title)) },
            text = { Text(stringResource(R.string.rk_remove_text, k.label)) },
            confirmButton = { TextButton(onClick = { removing = null; state.keyRemove(pc, k.id) { onRemoved(k.id) } }) { Text(stringResource(R.string.rk_remove), color = MaterialTheme.colorScheme.error) } },
            dismissButton = { TextButton(onClick = { removing = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun KeyPill(text: String, on: Boolean, onClick: () -> Unit) {
    val color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
    Text(
        text, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1,
        color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
        modifier = Modifier.clip(RoundedCornerShape(14.dp)).border(1.dp, color, RoundedCornerShape(14.dp))
            .background(if (on) MaterialTheme.colorScheme.primary.copy(alpha = 0.12f) else MaterialTheme.colorScheme.surface)
            .clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 7.dp),
    )
}
