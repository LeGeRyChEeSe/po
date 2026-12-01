package dev.po.remote.lab

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/*
 * The Design Lab's own small model: what every prototype shows, independent of the core's records
 * so that each design can be tried with every state at hand (a turn running, an approval, Po Labs
 * at work...). The scenario is realistic: the user's projects, Strata, Po Labs' notebook.
 */

enum class SessionState { Running, Waiting, Idle, Done, Failed }

data class DSession(
    val id: String,
    val title: String,
    val project: String,
    val state: SessionState,
    val updated: String,
    val preview: String,
    val unread: Boolean = false,
    val model: String = "Qwen 3.8 Flash",
)

data class DTool(val verb: String, val target: String, val ok: Boolean = true, val output: String = "", val diff: String = "")

sealed class DRow {
    data class User(val text: String) : DRow()
    data class Assistant(val text: String, val streaming: Boolean = false) : DRow()
    data class Thinking(val text: String, val seconds: Int) : DRow()
    /** A group of tool calls, one line: "Lu 3 fichiers, exécuté 2 commandes". */
    data class Tools(val summary: String, val tools: List<DTool>, val running: Boolean = false) : DRow()
    data class Notice(val text: String) : DRow()
    data class Image(val caption: String) : DRow()
}

data class DApproval(val tool: String, val what: String, val why: String)

enum class IdeaStatus { Working, Queued, Held, Trial, Later, Kept, Undone }

data class DIdea(
    val id: Int,
    val title: String,
    val kind: String,
    val status: IdeaStatus,
    val date: String,
    val sessions: Int = 0,
    val step: String? = null,
    val elapsed: String? = null,
    val testPlan: String = "",
)

data class DAgent(val name: String, val role: String, val task: String, val running: Boolean, val step: String, val elapsed: String, val model: String = "Qwen 3.8 Flash")

data class DGpu(val name: String, val usedGb: Float, val totalGb: Float, val load: Int, val temp: Int)

data class DPc(
    val name: String,
    val online: Boolean,
    val model: String,
    val engine: String,
    val contextUsed: Int,
    val contextWindow: Int,
    val ramUsedGb: Float,
    val ramTotalGb: Float,
    val gpus: List<DGpu>,
    val genSpeed: Float,
    val readSpeed: Float,
)

data class DProject(val name: String, val sessions: Int, val live: Int, val last: String, val emoji: String)

/** The demo, alive: what the user does in a prototype changes it, and a turn plays by itself. */
class DemoState(private val scope: CoroutineScope) {
    val sessions = mutableStateListOf(
        DSession("s1", "Interruptions prématurées de Po", "studio-video", SessionState.Running, "maintenant", "Je relance le watchdog et je vérifie la RAM…"),
        DSession("s2", "Refonte de l'app mobile", "Po", SessionState.Waiting, "2 min", "Autoriser : cargo build --release ?", unread = true),
        DSession("s3", "Vidéo Wan 2.2 en 480p", "studio-video", SessionState.Done, "1 h", "La vidéo est prête : 5 s, 480p, 98 s de calcul."),
        DSession("s4", "Notes chiffrées", "coffre-notes", SessionState.Idle, "hier", "Les tests passent (24/24)."),
        DSession("s5", "Boutique : intégration", "boutique-jeux", SessionState.Failed, "3 j", "Arrêté : la page a changé de structure."),
        DSession("s6", "Plan de la v0.2", "Po", SessionState.Idle, "5 j", "Plan enregistré : 7 étapes."),
    )

    val projects = listOf(
        DProject("Po", 10, 1, "2 min", "🐼"),
        DProject("studio-video", 8, 1, "maintenant", "🎬"),
        DProject("coffre-notes", 2, 0, "hier", "🔐"),
        DProject("boutique-jeux", 4, 0, "3 j", "🛒"),
        DProject("appli-tv", 3, 0, "12 nov.", "📺"),
    )

    val rows = mutableStateListOf<DRow>(
        DRow.User("Po s'arrête encore au milieu des longues générations ComfyUI. Trouve pourquoi et corrige."),
        DRow.Thinking("Le symptôme ressemble à un manque de RAM : Strata occupe 41 Go et ComfyUI charge Wan 2.2 en même temps. Je regarde d'abord les journaux du gardien, puis la file de ComfyUI.", 12),
        DRow.Tools(
            "Lu 3 fichiers, cherché 2 motifs",
            listOf(
                DTool("Lu", "guardian.log"),
                DTool("Lu", "gpu_alternance/watchdog.py"),
                DTool("Cherché", "« OOM » dans les journaux", output = "4 résultats"),
                DTool("Lu", "comfy_queue.json"),
                DTool("Cherché", "« release » dans watchdog.py", output = "2 résultats"),
            ),
        ),
        DRow.Assistant("**Cause trouvée** : le watchdog relance Strata pendant que ComfyUI tient encore 9 Go de RAM. Les deux se marchent dessus et Windows tue le plus gros.\n\nJe corrige l'ordre : ComfyUI libère d'abord, puis Strata revient."),
        DRow.Tools(
            "Modifié watchdog.py, exécuté 1 commande",
            listOf(
                DTool("Modifié", "gpu_alternance/watchdog.py", diff = "-    release_strata()\n+    wait_comfy_free(timeout=120)\n+    release_strata()"),
                DTool("Exécuté", "python -m pytest tests/test_watchdog.py", output = "6 passed in 2.1s"),
            ),
        ),
        DRow.Image("Mémoire pendant la génération (avant / après)"),
        DRow.Assistant("Je relance une génération de test pour vérifier en conditions réelles…", streaming = true),
        DRow.Tools("Exécution en cours", listOf(DTool("Exécute", "python run_wan.py --480p --seed 7")), running = true),
    )

    var approval by mutableStateOf<DApproval?>(DApproval("bash", "nvidia-smi --gpu-reset -i 1", "Réinitialise la carte graphique 4070 SUPER"))
    val queue = mutableStateListOf("Et pense à mettre à jour le README après")
    var running by mutableStateOf(true)
    var paused by mutableStateOf(false)
    var draft by mutableStateOf("")

    val ideas = mutableStateListOf(
        DIdea(12, "Corriger la course sur la langue dans les tests (po-tui)", "bug", IdeaStatus.Working, "aujourd'hui", sessions = 1, step = "Compile Po (2/3)…", elapsed = "6 min"),
        DIdea(2, "Les GIF animés s'affichent figés", "bug", IdeaStatus.Later, "28 nov.", sessions = 2, testPlan = "Ouvrez une session qui affiche une GIF : la miniature doit s'animer, et en plein écran aussi."),
        DIdea(1, "Lire les vidéos générées dans le terminal et l'app", "idée", IdeaStatus.Queued, "28 nov."),
        DIdea(5, "Génération vidéo native, sans script", "idée", IdeaStatus.Queued, "29 nov."),
        DIdea(11, "Lancer les longues générations détachées", "amélioration", IdeaStatus.Held, "29 nov."),
        DIdea(3, "Brancher des serveurs MCP comme outils", "idée", IdeaStatus.Kept, "28 nov.", sessions = 1),
        DIdea(4, "Essai téléphone à retirer", "idée", IdeaStatus.Undone, "29 nov.", sessions = 1),
    )
    var labsRunning by mutableStateOf(true)
    var trialWaiting by mutableStateOf(false)

    val agents = mutableStateListOf(
        DAgent("Explorateur", "explorer", "Trouver où le gardien libère la RAM", true, "Lit guardian.rs", "1 min 12 s"),
        DAgent("Relecteur", "reviewer", "Relire le correctif du watchdog", false, "Terminé · 2 remarques", "3 min"),
    )

    val pc = DPc(
        "PC-BUREAU", true, "Qwen 3.8 Flash Next", "Strata", 89_000, 131_072, 52.4f, 64f,
        listOf(DGpu("RTX 4070 SUPER", 11.2f, 12f, 93, 71), DGpu("RTX 3070 Ti", 2.1f, 8f, 12, 48)),
        genSpeed = 86f, readSpeed = 640f,
    )

    /** What the user sends: it shows at once, queued while a turn runs, answered otherwise. */
    fun send(text: String) {
        val t = text.trim()
        if (t.isEmpty()) return
        draft = ""
        if (running) {
            queue.add(t)
            return
        }
        rows.add(DRow.User(t))
        playTurn()
    }

    fun approve(granted: Boolean) {
        approval = null
        rows.add(DRow.Notice(if (granted) "Autorisé : nvidia-smi --gpu-reset -i 1" else "Refusé : la carte n'est pas réinitialisée"))
    }

    fun stop() {
        running = false
        val last = rows.indexOfLast { it is DRow.Tools && it.running }
        if (last >= 0) rows[last] = (rows[last] as DRow.Tools).copy(summary = "Arrêté", running = false)
        val streaming = rows.indexOfLast { it is DRow.Assistant && it.streaming }
        if (streaming >= 0) rows[streaming] = (rows[streaming] as DRow.Assistant).copy(streaming = false)
        rows.add(DRow.Notice("Tour arrêté"))
    }

    fun moveIdea(from: Int, to: Int) {
        if (from == to || from !in ideas.indices || to !in ideas.indices) return
        ideas.add(to, ideas.removeAt(from))
    }

    fun setIdea(id: Int, status: IdeaStatus) {
        val at = ideas.indexOfFirst { it.id == id }
        if (at >= 0) ideas[at] = ideas[at].copy(status = status)
    }

    fun startIdea(id: Int) {
        ideas.replaceAll { if (it.status == IdeaStatus.Working) it.copy(status = IdeaStatus.Queued, step = null, elapsed = null) else it }
        val at = ideas.indexOfFirst { it.id == id }
        if (at < 0) return
        val idea = ideas.removeAt(at).copy(status = IdeaStatus.Working, step = "Lit la carte du code…", elapsed = "0 s", sessions = ideas.size.coerceAtLeast(0) + 1)
        ideas.add(0, idea)
        labsRunning = true
    }

    /** A short turn played by itself: thinking, tools, an answer written as it comes. */
    private fun playTurn() {
        running = true
        scope.launch {
            delay(600)
            rows.add(DRow.Thinking("Je regarde ce qui est demandé et le fichier concerné.", 3))
            delay(900)
            rows.add(DRow.Tools("Lecture en cours", listOf(DTool("Lit", "README.md")), running = true))
            delay(1200)
            rows[rows.lastIndex] = DRow.Tools("Lu 1 fichier", listOf(DTool("Lu", "README.md")))
            val answer = "C'est fait : j'ai ajouté une section « Watchdog » au README, avec l'ordre de libération de la mémoire."
            rows.add(DRow.Assistant("", streaming = true))
            var shown = ""
            for (word in answer.split(" ")) {
                shown = if (shown.isEmpty()) word else "$shown $word"
                rows[rows.lastIndex] = DRow.Assistant(shown, streaming = true)
                delay(55)
            }
            rows[rows.lastIndex] = DRow.Assistant(shown)
            running = false
            if (queue.isNotEmpty()) {
                val next = queue.removeAt(0)
                rows.add(DRow.User(next))
                playTurn()
            }
        }
    }
}
