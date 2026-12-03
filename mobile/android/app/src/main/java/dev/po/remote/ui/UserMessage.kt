package dev.po.remote.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.ItemKind
import uniffi.po_mobile.ItemRec
import uniffi.po_mobile.ToolStatus

/** The fingerprint the PC checks a message by (FNV-1a over the trimmed text, as po-agent does). */
internal fun textHash(text: String): String {
    var h = 0x811c9dc5.toInt()
    for (b in text.trim { it.isWhitespace() }.toByteArray(Charsets.UTF_8)) {
        h = (h xor (b.toInt() and 0xff)) * 16777619
    }
    return Integer.toHexString(h)
}

/** What a step back does with what was done since: asked each time. */
private enum class Going { Back, EditBack }

/**
 * A message the user wrote. A touch opens a small menu beside it: copy, edit (and send it as the
 * next message, or go back to it and send it from there), go back to it, branch from it. A message
 * whose turn failed says why and offers to send it again - Po never does by itself.
 */
@Composable
internal fun UserBubble(state: AppState, row: ItemRec, shown: String, actions: Boolean) {
    val context = LocalContext.current
    val po = LocalPo.current
    var menu by remember { mutableStateOf(false) }
    var editing by remember { mutableStateOf<String?>(null) }
    var going by remember { mutableStateOf<Pair<Going, String>?>(null) }
    // Its place among the user's messages, as the PC counts them.
    val at = state.rows.indexOfFirst { it === row }
    val users = if (at < 0) null else state.rows.subList(0, at).count { it.kind == ItemKind.USER }
    val hash = textHash(row.text)
    val failed = row.status == ToolStatus.ERROR
    val busy = state.running
    Column(horizontalAlignment = Alignment.End) {
        Box {
            Surface(
                color = if (failed) MaterialTheme.colorScheme.errorContainer else MaterialTheme.colorScheme.primaryContainer,
                shape = RoundedCornerShape(18.dp, 18.dp, 4.dp, 18.dp),
                modifier = if (actions && users != null) Modifier.foldOnTap { menu = true } else Modifier,
            ) {
                SelectionContainer { Text(rich(shown, po.link), Modifier.padding(horizontal = 14.dp, vertical = 10.dp).widthIn(max = 320.dp), style = MaterialTheme.typography.bodyLarge) }
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(text = { Text(stringResource(R.string.copy)) }, leadingIcon = { Icon(PoIcons.Copy, null, Modifier.size(18.dp)) }, onClick = {
                    menu = false
                    copy(context, row.text)
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.um_edit)) }, leadingIcon = { Icon(Icons.Default.Edit, null, Modifier.size(18.dp)) }, onClick = {
                    menu = false
                    editing = row.text
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.um_back)) }, leadingIcon = { Icon(Icons.Default.Refresh, null, Modifier.size(18.dp)) }, enabled = !busy, onClick = {
                    menu = false
                    going = Going.Back to row.text
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.um_fork)) }, leadingIcon = { Icon(PoIcons.Fork, null, Modifier.size(18.dp)) }, onClick = {
                    menu = false
                    users?.let { state.fork(it, draft = row.text) }
                })
            }
        }
        // Failed: why, and the way to send it again.
        if (failed && users != null) {
            Row(Modifier.padding(top = 4.dp).widthIn(max = 320.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(row.detail, fontSize = 12.sp, color = MaterialTheme.colorScheme.error, modifier = Modifier.weight(1f, fill = false), maxLines = 2)
                Spacer(Modifier.width(8.dp))
                Row(
                    Modifier.clip(RoundedCornerShape(12.dp)).clickable(enabled = !busy) { state.resend(users, hash) }.padding(horizontal = 10.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Default.Refresh, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary)
                    Spacer(Modifier.width(4.dp))
                    Text(stringResource(R.string.um_resend), fontSize = 13.sp, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
    editing?.let { original ->
        var text by remember(original) { mutableStateOf(original) }
        AlertDialog(
            onDismissRequest = { editing = null },
            title = { Text(stringResource(R.string.um_edit)) },
            text = { OutlinedTextField(text, { text = it }, modifier = Modifier.fillMaxWidth().heightIn(min = 120.dp)) },
            confirmButton = {
                Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    TextButton(enabled = text.isNotBlank(), onClick = {
                        editing = null
                        state.sendText(text)
                    }) { Text(stringResource(R.string.um_send_next)) }
                    TextButton(enabled = text.isNotBlank() && !busy, onClick = {
                        editing = null
                        going = Going.EditBack to text
                    }) { Text(stringResource(R.string.um_send_from_here), fontWeight = FontWeight.SemiBold) }
                    // In the same column: beside it, the dialog's own row laid it over these.
                    TextButton(onClick = { editing = null }) { Text(stringResource(R.string.cancel)) }
                }
            },
        )
    }
    going?.let { (how, text) ->
        AlertDialog(
            onDismissRequest = { going = null },
            title = { Text(stringResource(R.string.um_back_title)) },
            text = { Text(stringResource(R.string.um_back_hint)) },
            confirmButton = {
                Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    TextButton(onClick = {
                        going = null
                        users?.let { state.rewindTo(it, hash, undo = true, send = text.takeIf { how == Going.EditBack }, draft = text) }
                    }) { Text(stringResource(R.string.um_undo_all), color = MaterialTheme.colorScheme.error) }
                    TextButton(onClick = {
                        going = null
                        users?.let { state.rewindTo(it, hash, undo = false, send = text.takeIf { how == Going.EditBack }, draft = text) }
                    }) { Text(stringResource(R.string.um_keep_done), fontWeight = FontWeight.SemiBold) }
                    TextButton(onClick = { going = null }) { Text(stringResource(R.string.cancel)) }
                }
            },
        )
    }
}
