package dev.po.remote.ui

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.po_mobile.ItemRec

/** A terminal's colours, the same in the light theme: it reads as a terminal anywhere. */
private val TermBg = Color(0xFF0F1318)
private val TermText = Color(0xFFD5DAE0)
private val TermPrompt = Color(0xFF5FD38D)
private val TermError = Color(0xFFFF7B72)

/** The tools that run a command: their call reads as a line typed at a prompt. */
internal fun isShell(tool: ItemRec): Boolean = tool.title == "bash" || tool.title == "shell" || tool.title == "powershell"

/** The last `n` lines of `text`, without the empty line a final newline leaves. */
internal fun lastLines(text: String, n: Int): List<String> {
    val lines = text.trimEnd('\n', '\r').lines()
    return if (lines.size <= n) lines else lines.takeLast(n)
}

/**
 * A command as a terminal shows it: the line typed after its prompt (`$`, in colour), then what it
 * printed, in one dark box. While it runs, its last lines come as it prints them, with a cursor;
 * `tail` limits the box to that many lines from the end (the line under a running call).
 */
@Composable
internal fun TerminalBox(
    command: String,
    output: String,
    running: Boolean,
    modifier: Modifier = Modifier,
    shell: Boolean = true,
    failed: Boolean = false,
    tail: Int? = null,
) {
    val blink by rememberInfiniteTransition(label = "cursor").animateFloat(1f, 0f, infiniteRepeatable(tween(530), RepeatMode.Reverse), label = "blink")
    Column(modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(TermBg).padding(horizontal = 12.dp, vertical = 10.dp)) {
        val wide = rememberScrollState()
        SelectionContainer {
            Column(if (tail == null) Modifier.horizontalScroll(wide) else Modifier) {
                // The input: what was typed, apart from what came back.
                Text(
                    buildAnnotatedString {
                        withStyle(SpanStyle(color = TermPrompt, fontWeight = FontWeight.Bold)) { append(if (shell) "$ " else "› ") }
                        withStyle(SpanStyle(color = TermText, fontWeight = FontWeight.SemiBold)) { append(command.trim()) }
                    },
                    style = Mono, softWrap = tail == null, maxLines = if (tail != null) 2 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis,
                )
                val lines = if (tail != null) lastLines(output, tail) else if (running) lastLines(output, 60) else output.trimEnd().lines()
                if (lines.any { it.isNotBlank() } || running) Spacer(Modifier.height(6.dp))
                val shown = remember(lines) { lines.joinToString("\n") }
                if (shown.isNotBlank() || running) {
                    Text(
                        buildAnnotatedString {
                            withStyle(SpanStyle(color = if (failed) TermError else TermText.copy(alpha = 0.86f))) { append(shown) }
                            if (running) withStyle(SpanStyle(color = TermPrompt.copy(alpha = blink))) { append(if (shown.isEmpty()) "▍" else " ▍") }
                        },
                        style = Mono.copy(fontSize = 12.5.sp, lineHeight = 17.sp), softWrap = false,
                        overflow = if (tail != null) TextOverflow.Clip else TextOverflow.Visible,
                    )
                }
            }
        }
    }
}
