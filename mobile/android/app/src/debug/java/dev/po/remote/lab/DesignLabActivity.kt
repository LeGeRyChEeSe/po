package dev.po.remote.lab

import android.content.Context
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt

/** One prototype of the redesign: its name, one line on its idea, and its screen. */
class Design(
    val code: String,
    val name: String,
    val idea: String,
    val content: @Composable (demo: DemoState, dark: Boolean) -> Unit,
)

/**
 * Po Design Lab: the redesign's prototypes in one app. A floating button switches between them
 * (tap: the next one; hold: the list, light/dark, a fresh demo). It can be dragged anywhere so it
 * never hides what is being tried.
 */
class DesignLabActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val prefs = getSharedPreferences("designlab", Context.MODE_PRIVATE)
        setContent {
            var index by remember { mutableIntStateOf(prefs.getInt("design", 0).coerceIn(0, DESIGNS.lastIndex)) }
            var dark by remember { mutableStateOf(prefs.getBoolean("dark", true)) }
            var generation by remember { mutableIntStateOf(0) }
            var picker by remember { mutableStateOf(false) }
            val scope = rememberCoroutineScope()
            val demo = remember(generation) { DemoState(scope) }
            val haptic = LocalHapticFeedback.current
            Box(Modifier.fillMaxSize()) {
                AnimatedContent(
                    targetState = index,
                    transitionSpec = { fadeIn(tween(220)) togetherWith fadeOut(tween(160)) },
                    label = "design",
                ) { shown ->
                    key(shown, generation) { DESIGNS[shown].content(demo, dark) }
                }
                SwitchButton(
                    code = DESIGNS[index].code,
                    prefs = prefs,
                    onTap = {
                        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        index = (index + 1) % DESIGNS.size
                        prefs.edit().putInt("design", index).apply()
                    },
                    onHold = {
                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                        picker = true
                    },
                )
                if (picker) {
                    Picker(
                        current = index,
                        dark = dark,
                        onPick = { index = it; prefs.edit().putInt("design", it).apply(); picker = false },
                        onDark = { dark = it; prefs.edit().putBoolean("dark", it).apply() },
                        onReset = { generation++; picker = false },
                        onClose = { picker = false },
                    )
                }
            }
        }
    }
}

/** The floating switch: small, draggable, its place kept. */
@Composable
private fun SwitchButton(code: String, prefs: android.content.SharedPreferences, onTap: () -> Unit, onHold: () -> Unit) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val density = LocalDensity.current
        val size = 52.dp
        val sizePx = with(density) { size.toPx() }
        val maxX = with(density) { maxWidth.toPx() } - sizePx
        val maxY = with(density) { maxHeight.toPx() } - sizePx
        var x by remember { mutableFloatStateOf(prefs.getFloat("x", maxX - with(density) { 12.dp.toPx() })) }
        var y by remember { mutableFloatStateOf(prefs.getFloat("y", maxY * 0.42f)) }
        Box(
            Modifier
                .offset { IntOffset(x.coerceIn(0f, maxX).roundToInt(), y.coerceIn(0f, maxY).roundToInt()) }
                .size(size)
                .shadow(10.dp, CircleShape)
                .clip(CircleShape)
                .background(Color(0xFF1F8A87))
                .border(2.dp, Color(0xFFFFC94D), CircleShape)
                .pointerInput(Unit) {
                    detectDragGestures(onDragEnd = { prefs.edit().putFloat("x", x).putFloat("y", y).apply() }) { change, drag ->
                        change.consume()
                        x = (x + drag.x).coerceIn(0f, maxX)
                        y = (y + drag.y).coerceIn(0f, maxY)
                    }
                }
                .pointerInput(Unit) { detectTapGestures(onTap = { onTap() }, onLongPress = { onHold() }) },
            contentAlignment = Alignment.Center,
        ) {
            Text(code, color = Color.White, fontWeight = FontWeight.Black, fontSize = 15.sp)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Picker(current: Int, dark: Boolean, onPick: (Int) -> Unit, onDark: (Boolean) -> Unit, onReset: () -> Unit, onClose: () -> Unit) {
    ModalBottomSheet(onDismissRequest = onClose, containerColor = Color(0xFF15181F), contentColor = Color(0xFFEDEFF5)) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("Po Design Lab", fontSize = 22.sp, fontWeight = FontWeight.Bold)
            Text("Touchez le bouton flottant pour passer au design suivant, maintenez-le pour revenir ici. Il se déplace en le faisant glisser.", fontSize = 14.sp, color = Color(0xFFA9AFBF))
            DESIGNS.forEachIndexed { i, design ->
                Row(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(16.dp))
                        .background(if (i == current) Color(0xFF233038) else Color(0xFF1C2029))
                        .clickable { onPick(i) }
                        .padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(38.dp).clip(CircleShape).background(Color(0xFF1F8A87)), contentAlignment = Alignment.Center) {
                        Text(design.code, color = Color.White, fontWeight = FontWeight.Black)
                    }
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(design.name, fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
                        Text(design.idea, fontSize = 13.sp, color = Color(0xFFA9AFBF))
                    }
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Thème sombre", Modifier.weight(1f), fontSize = 15.sp)
                Switch(checked = dark, onCheckedChange = onDark)
            }
            Text(
                "Repartir d'une démo neuve",
                Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Color(0xFF1C2029)).clickable { onReset() }.padding(14.dp),
                fontSize = 15.sp,
                color = Color(0xFFFFC94D),
            )
            Spacer(Modifier.height(4.dp))
        }
    }
}
