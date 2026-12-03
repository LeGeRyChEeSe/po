package dev.po.remote.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.IdentityRec

/**
 * Identities, as Termius has them: a user with a key of the keychain and/or a password, under a
 * name, picked for any connection. Changing one changes every connection that uses it.
 */
@Composable
internal fun IdentityChooser(state: AppState, pc: String, chosen: String?, onChoose: (IdentityRec?) -> Unit) {
    var identities by remember { mutableStateOf<List<IdentityRec>>(emptyList()) }
    var editing by remember { mutableStateOf<IdentityRec?>(null) }
    var creating by remember { mutableStateOf(false) }
    var managing by remember { mutableStateOf(false) }
    fun reload(select: String? = null) = state.identities(pc) { list ->
        identities = list
        if (select != null) onChoose(list.firstOrNull { it.id == select })
    }
    LaunchedEffect(pc) { reload() }

    Text(stringResource(R.string.ri_identity), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        IdPill(stringResource(R.string.ri_none), chosen == null) { onChoose(null) }
        identities.forEach { i -> IdPill("${i.label} · ${i.user}", chosen == i.id) { onChoose(i) } }
        IdPill("+ " + stringResource(R.string.ri_new), false) { creating = true }
        if (identities.isNotEmpty()) IdPill(stringResource(R.string.ri_manage), false) { managing = true }
    }
    identities.firstOrNull { it.id == chosen }?.let { i ->
        Text(describe(i), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary)
    }

    if (creating || editing != null) IdentityEditor(state, pc, editing, onClose = { creating = false; editing = null }) { id ->
        creating = false
        editing = null
        reload(select = id)
    }
    if (managing) IdentitiesSheet(state, pc, identities, onClose = { managing = false }, onEdit = { managing = false; editing = it }) { removed ->
        if (removed == chosen) onChoose(null)
        reload()
    }
}

@Composable
private fun describe(i: IdentityRec): String {
    val parts = buildList {
        add(i.user)
        if (i.key != null) add(stringResource(R.string.ri_with_key))
        if (i.password) add(stringResource(R.string.ri_with_password))
    }
    return parts.joinToString(" · ")
}

/** A new identity, or one changed: its name, its user, a key of the keychain and/or a password. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun IdentityEditor(state: AppState, pc: String, old: IdentityRec?, onClose: () -> Unit, onSaved: (String) -> Unit) {
    var label by remember { mutableStateOf(old?.label.orEmpty()) }
    var user by remember { mutableStateOf(old?.user.orEmpty()) }
    var key by remember { mutableStateOf(old?.key) }
    var password by remember { mutableStateOf("") }
    var forget by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 16.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(if (old == null) R.string.ri_new_title else R.string.ri_edit_title), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            Text(stringResource(R.string.ri_hint), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            OutlinedTextField(label, { label = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.ri_name)) }, placeholder = { Text(stringResource(R.string.ri_name_hint)) })
            OutlinedTextField(user, { user = it }, singleLine = true, modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.pj_share_user)) })
            KeyChooser(state, pc, key, noneLabel = stringResource(R.string.ri_no_key)) { key = it }
            OutlinedTextField(
                password, { password = it; forget = false }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                label = { Text(stringResource(R.string.rm_password)) },
                placeholder = { if (old?.password == true && !forget) Text(stringResource(R.string.ri_password_kept)) },
                visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
            )
            if (old?.password == true && password.isEmpty()) {
                IdPill(stringResource(if (forget) R.string.ri_password_forgotten else R.string.ri_forget_password), forget) { forget = !forget }
            }
            Text(stringResource(R.string.ri_password_where), fontSize = 11.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            error?.let { Text(it, fontSize = 12.sp, color = MaterialTheme.colorScheme.error) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = onClose) { Text(stringResource(R.string.cancel)) }
                TextButton(enabled = user.isNotBlank(), onClick = {
                    // Empty: kept as it is; "forget": removed.
                    val pass = when {
                        password.isNotEmpty() -> password
                        forget -> ""
                        else -> null
                    }
                    state.identitySave(pc, old?.id, label.trim(), user.trim(), key, pass, failed = { error = it }) { onSaved(it) }
                }) { Text(stringResource(R.string.ri_save), fontWeight = FontWeight.SemiBold) }
            }
        }
    }
}

/** Every identity: changed or removed. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun IdentitiesSheet(state: AppState, pc: String, identities: List<IdentityRec>, onClose: () -> Unit, onEdit: (IdentityRec) -> Unit, onRemoved: (String) -> Unit) {
    var removing by remember { mutableStateOf<IdentityRec?>(null) }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 16.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.ri_identities), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            identities.forEach { i ->
                CutCard(MaterialTheme.colorScheme.outlineVariant) {
                    Text(i.label, fontWeight = FontWeight.SemiBold)
                    Text(describe(i), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        IdPill(stringResource(R.string.ri_edit), false) { onEdit(i) }
                        IdPill(stringResource(R.string.rk_remove), false) { removing = i }
                    }
                }
            }
        }
    }
    removing?.let { i ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text(stringResource(R.string.ri_remove_title)) },
            text = { Text(stringResource(R.string.ri_remove_text, i.label)) },
            confirmButton = { TextButton(onClick = { removing = null; state.identityRemove(pc, i.id) { onRemoved(i.id) } }) { Text(stringResource(R.string.rk_remove), color = MaterialTheme.colorScheme.error) } },
            dismissButton = { TextButton(onClick = { removing = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun IdPill(text: String, on: Boolean, onClick: () -> Unit) {
    val color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
    Text(
        text, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1,
        color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
        modifier = Modifier.clip(RoundedCornerShape(14.dp)).border(1.dp, color, RoundedCornerShape(14.dp))
            .background(if (on) MaterialTheme.colorScheme.primary.copy(alpha = 0.12f) else MaterialTheme.colorScheme.surface)
            .clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 7.dp),
    )
}
