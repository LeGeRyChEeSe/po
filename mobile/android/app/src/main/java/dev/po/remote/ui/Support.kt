package dev.po.remote.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.po.remote.AppState
import dev.po.remote.R
import uniffi.po_mobile.SupportDraftRec
import uniffi.po_mobile.SupportSentRec

/**
 * "Ask for support of this version": what will be sent to Po's GitHub (the engine, its version,
 * Po's, the system and cards - nothing personal), a field to say what breaks or is missing, and
 * one button. The issue is created from the PC with Po's GitHub connection; the same version
 * already asked for gets a comment instead.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SupportSheet(state: AppState, pc: String, kind: String, name: String, onClose: () -> Unit) {
    val context = LocalContext.current
    var draft by remember { mutableStateOf<SupportDraftRec?>(null) }
    var extra by remember { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    var sent by remember { mutableStateOf<SupportSentRec?>(null) }
    var status by remember { mutableStateOf<uniffi.po_mobile.SupportStatusRec?>(null) }
    var details by remember { mutableStateOf(false) }
    LaunchedEffect(kind) {
        state.supportDraft(pc, kind) { draft = it }
        state.supportStatus(pc, kind) { status = it }
    }
    val open = { url: String -> runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } }
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 20.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.sp_title, name), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            Text(stringResource(R.string.sp_intro), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
            val shown = draft
            if (shown == null) {
                Box(Modifier.fillMaxWidth().height(120.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp) }
            } else {
                // What matters: the version asked for, against the one Po supports.
                CutCard(LocalPo.current.warn) {
                    Text(stringResource(R.string.sp_asked_version), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(status?.version?.substringBefore(" (") ?: "-", fontSize = 20.sp, fontWeight = FontWeight.Bold)
                    Text(stringResource(R.string.sp_supported_version), fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp))
                    Text(status?.checked ?: "-", fontSize = 16.sp, fontWeight = FontWeight.SemiBold, color = LocalPo.current.ok)
                }
                Text(stringResource(R.string.sp_private), fontSize = 12.sp, color = LocalPo.current.ok)
                // Everything that goes in the issue, for whoever wants to see it.
                Text(
                    stringResource(if (details) R.string.sp_hide_details else R.string.sp_show_details), fontSize = 12.sp, color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { details = !details }.padding(vertical = 4.dp),
                )
                if (details) Text(
                    stringResource(R.string.sp_what, shown.repo) + "\n\n" + shown.title + "\n\n" + facts(shown.body),
                    fontFamily = FontFamily.Monospace, fontSize = 11.sp,
                    modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).padding(12.dp),
                )
            }
            val result = sent
            when {
                result?.url != null -> {
                    Text(stringResource(if (result.new) R.string.sp_created else R.string.sp_commented), fontWeight = FontWeight.SemiBold, color = LocalPo.current.ok)
                    SupportButton(stringResource(R.string.sp_see)) { open(result.url!!) }
                }
                result?.loginUrl != null -> {
                    Text(stringResource(R.string.sp_login, result.loginCode.orEmpty()), fontSize = 13.sp)
                    Text(result.loginCode.orEmpty(), fontFamily = FontFamily.Monospace, fontSize = 22.sp, fontWeight = FontWeight.Bold)
                    SupportButton(stringResource(R.string.sp_open_github)) { open(result.loginUrl!!) }
                    SupportButton(stringResource(R.string.sp_send_again)) {
                        sending = true
                        state.supportSend(pc, kind, extra) { sent = it; sending = false }
                    }
                }
                else -> {
                    OutlinedTextField(
                        extra, { extra = it }, modifier = Modifier.fillMaxWidth().heightIn(min = 110.dp), minLines = 3,
                        label = { Text(stringResource(R.string.sp_extra)) }, placeholder = { Text(stringResource(R.string.sp_extra_hint)) },
                    )
                    if (sending) CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                    else SupportButton(stringResource(R.string.sp_send), enabled = shown != null) {
                        sending = true
                        state.supportSend(pc, kind, extra) { sent = it; sending = false }
                    }
                }
            }
        }
    }
}

/** The table of the issue as plain lines: `Engine: ComfyUI`. */
private fun facts(body: String): String =
    body.lines().filter { it.startsWith("| ") && !it.startsWith("| |") }.joinToString("\n") { line ->
        val cells = line.trim('|').split('|').map { it.trim() }
        if (cells.size >= 2) "${cells[0]} : ${cells[1]}" else line
    }

@Composable
private fun SupportButton(text: String, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        Modifier.fillMaxWidth().height(48.dp).clip(RoundedCornerShape(24.dp))
            .background(if (enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHighest)
            .clickable(enabled = enabled, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Text(text, color = if (enabled) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant, fontWeight = FontWeight.SemiBold) }
}
