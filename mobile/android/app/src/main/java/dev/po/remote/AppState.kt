package dev.po.remote

import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.speech.tts.TextToSpeech
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.app.NotificationCompat
import dev.po.remote.ui.AppTheme
import dev.po.remote.ui.Appearance
import dev.po.remote.ui.Verbosity
import uniffi.po_mobile.Alert
import uniffi.po_mobile.ApprovalRec
import uniffi.po_mobile.CommandRec
import uniffi.po_mobile.CoreException
import uniffi.po_mobile.InputRec
import uniffi.po_mobile.ItemRec
import uniffi.po_mobile.LinkState
import uniffi.po_mobile.LoadingRec
import uniffi.po_mobile.Listener
import uniffi.po_mobile.MenuRec
import uniffi.po_mobile.PcInfo
import uniffi.po_mobile.ProjectRec
import uniffi.po_mobile.QuestionRec
import uniffi.po_mobile.SessionRec
import uniffi.po_mobile.SessionUpdate
import uniffi.po_mobile.SignIn
import uniffi.po_mobile.StatusRec
import uniffi.po_mobile.SubagentRec
import uniffi.po_mobile.UsageRec
import java.util.Locale

enum class AppLanguage(val code: String, val resName: Int) {
    SYSTEM("", R.string.lang_system),
    FR("fr", R.string.lang_fr),
    EN("en", R.string.lang_en);

    companion object {
        fun of(code: String?): AppLanguage = entries.firstOrNull { it.code == code } ?: SYSTEM
    }
}

/** Where the user is. */
sealed class Screen {
    data object SignIn : Screen()
    data object Home : Screen()
    data object Projects : Screen()
    data class Project(val pc: String, val path: String, val name: String) : Screen()
    data class Conversation(val pc: String, val key: String) : Screen()
    data object Settings : Screen()
    data object Studio : Screen()
    data object Benches : Screen()
    /** Optimizing a model's settings on the PC: what to keep, then its progress, live. */
    data class Optimize(val pc: String, val model: String, val label: String) : Screen()
    /** Every model of the PC by its optimization: done, worth doing, running - started or stopped in one touch. */
    data class Optimizations(val pc: String) : Screen()
    data object Labs : Screen()
    data object Pc : Screen()
    data class Engine(val kind: String) : Screen()
    data object Welcome : Screen()
}

/** A file sent to the PC, waiting in the input to go with the next message. */
data class Attachment(val name: String, val mention: String, val image: Boolean)

/** A key of a session still being opened on the PC: the screen shows it loading meanwhile. */
const val OPENING = "opening:"

/**
 * Everything the screens show, kept as Compose state, and the actions on the core. The core's
 * calls block: they run on the app's threads, and their results come back on the main one.
 */
class AppState(private val app: PoApp) : Listener {
    private val main = Handler(Looper.getMainLooper())
    private val prefs = app.getSharedPreferences("po", Context.MODE_PRIVATE)

    // The values the user entered for the Studio's settings, kept on the phone ("studio.custom.<key>").
    private val customs = androidx.compose.runtime.mutableStateMapOf<String, List<String>>()

    fun customValues(key: String): List<String> = customs.getOrPut(key) {
        prefs.getString("studio.custom.$key", "").orEmpty().split('|').filter { it.isNotBlank() }
    }

    fun addCustomValue(key: String, value: String) {
        val now = (customValues(key) - value) + value
        customs[key] = now
        prefs.edit().putString("studio.custom.$key", now.joinToString("|")).apply()
    }

    fun removeCustomValue(key: String, value: String) {
        val now = customValues(key) - value
        customs[key] = now
        prefs.edit().putString("studio.custom.$key", now.joinToString("|")).apply()
    }

    /** A text of the app, for code that is not a composable. */
    fun appString(id: Int, vararg args: Any): String = app.getString(id, *args)

    var account by mutableStateOf<String?>(null)
    var signIn by mutableStateOf<SignIn?>(null)
    var busyText by mutableStateOf<String?>(null)
    var error by mutableStateOf<String?>(null)
    var toast by mutableStateOf<String?>(null)

    var theme by mutableStateOf(AppTheme.of(prefs.getString("theme", null)))
        private set
    var appearance by mutableStateOf(Appearance.of(prefs.getString("appearance", null)))
        private set
    var verbosity by mutableStateOf(Verbosity.of(prefs.getString("verbosity", null)))
        private set
    var language by mutableStateOf(AppLanguage.of(prefs.getString("language", null)))
        private set
    /** How the projects page shows them: "Cards", "Grid" or "List". */
    var projectsView by mutableStateOf(prefs.getString("projects_view", null) ?: "Cards")
        private set

    fun chooseProjectsView(view: String) {
        projectsView = view
        prefs.edit().putString("projects_view", view).apply()
    }
    var globalLoading by mutableStateOf<LoadingRec?>(null)

    var pcs by mutableStateOf<List<PcInfo>>(emptyList())
    var ready by mutableStateOf(true)
    var refreshing by mutableStateOf(false)
    /** Why the PCs could not be listed (GitHub out of reach): shown in place of "no PC", which
     *  was untrue then, and tried again on its own. */
    var pcsError by mutableStateOf<String?>(null)
    private var pcsRetry = 0
    val links = mutableStateMapOf<String, LinkState>()
    val projects = mutableStateMapOf<String, List<ProjectRec>>()
    val projectsLoading = mutableStateMapOf<String, Boolean>()
    var sessions by mutableStateOf<List<SessionRec>>(emptyList())
    var sessionsLoading by mutableStateOf(false)

    // The conversation shown.
    var open by mutableStateOf<Pair<String, String>?>(null)
    val rows = mutableStateListOf<ItemRec>()
    var status by mutableStateOf<StatusRec?>(null)
    var running by mutableStateOf(false)
    var approval by mutableStateOf<ApprovalRec?>(null)
    var question by mutableStateOf<QuestionRec?>(null)
    /** The approval or question the user swiped away unanswered: it still waits, under the
     *  composer, until they open it again or write instead. */
    var setAside by mutableStateOf<Set<ULong>>(emptySet())
    var closed by mutableStateOf(false)
    var subagents by mutableStateOf<List<SubagentRec>>(emptyList())
    /** Nothing received yet for the conversation shown: the screen says it is loading. */
    var loading by mutableStateOf(false)
    var commands by mutableStateOf<List<CommandRec>>(emptyList())
    var draft by mutableStateOf("")
    /** What was typed in each conversation left without sending it, by its key. */
    private val drafts = mutableMapOf<String, String>()
    /** Counts what the user sent: the conversation then goes to its end. */
    var sent by mutableStateOf(0)
    val attachments = mutableStateListOf<Attachment>()
    var uploading by mutableStateOf(0)

    // A command's menu: what it shows, the line it was built from (a live one is asked again),
    // and whether it is being asked.
    var menu by mutableStateOf<MenuRec?>(null)
    var menuLine by mutableStateOf<String?>(null)
    var menuLoading by mutableStateOf(false)
    /** The screens a session offered (`pc|key|line`) already opened here: once each. */
    private val offered = mutableSetOf<String>()

    // Dictation, transcribed by the PC.
    var recording by mutableStateOf(false)
    var transcribing by mutableStateOf(false)
    private var recorder: VoiceRecorder? = null

    // What the PC is using, for the context and hardware sheets (asked while open).
    var usage by mutableStateOf<UsageRec?>(null)
    var hardwareSheetOpen by mutableStateOf(false)
    var hardwarePc by mutableStateOf<String?>(null)
    var modelSheetOpen by mutableStateOf(false)
    /** The side menu, reachable from every page (its ☰ at the top left): no need to go back to the cockpit. */
    var menuOpen by mutableStateOf(false)

    fun openModelSheet() {
        modelSheetOpen = true
    }

    fun openHardware(pc: String? = null) {
        val targetPc = pc ?: open?.first ?: pcs.firstOrNull { it.reachable }?.id ?: pcs.firstOrNull()?.id
        hardwarePc = targetPc
        refreshUsage(targetPc)
        go(Screen.Pc)
    }

    /** Back to the cockpit, from anywhere: the name of the app does it. */
    fun home() {
        if (stack.any { it is Screen.Conversation }) closeConversation()
        stack.clear()
        stack.add(Screen.Home)
    }

    /** The models the PC can start, described in full (all engines); null while asked. */
    var modelChoices by mutableStateOf<List<uniffi.po_mobile.ModelChoiceRec>?>(null)
        private set

    /** The default model's name, for the cockpit's button: known once the models were listed. */
    var defaultModelLabel by mutableStateOf<String?>(null)
        private set

    fun loadModelChoices(pc: String, done: () -> Unit = {}) {
        app.io.execute {
            val result = runCatching { app.core.models(pc) }
            ui {
                result.onSuccess { list ->
                    modelChoices = list
                    defaultModelLabel = list.firstOrNull { it.default }?.label
                }.onFailure { if (modelChoices == null) modelChoices = emptyList() }
                done()
            }
        }
    }

    /** Loads a model on the PC (the default one without `id`): the cockpit follows it. */
    fun loadModel(pc: String, id: String?) {
        work(null, { app.core.loadModel(pc, id) }) {
            toast = it
            refreshCockpit(pc)
        }
    }

    /**
     * Starts a model on the PC once the user confirmed: `mode` "beside" keeps the models loaded,
     * "replace" stops them first, null lets Po stop the one it kept before.
     */
    fun loadModelAs(pc: String, id: String, mode: String?) {
        work(null, { if (mode == null) app.core.loadModel(pc, id) else app.core.loadModelAs(pc, id, mode) }) {
            toast = it
            refreshCockpit(pc)
            refreshUsage(pc)
        }
    }

    /** A model made a favourite (or no longer), kept on the PC: shown at once, put back if the PC refused. */
    fun setFavorite(pc: String, id: String, on: Boolean) {
        modelChoices = modelChoices?.map { if (it.id == id) it.copy(favorite = on) else it }
        work(null, { app.core.modelSettingSet(pc, id, "favorite", if (on) "1" else "") }, failed = { toast = it.message; loadModelChoices(pc) })
    }

    /** The PC's model packs, and the roles a pack's model can take; null while asked. */
    var packs by mutableStateOf<uniffi.po_mobile.PacksRec?>(null)
        private set

    fun loadPacks(pc: String) {
        work(null, { app.core.packs(pc) }, failed = { if (packs == null) packs = uniffi.po_mobile.PacksRec(emptyList(), emptyList()) }) { packs = it }
    }

    /** How reliable each model has been per kind of task on the PC; null while asked. */
    var reliability by mutableStateOf<uniffi.po_mobile.ReliabilityBookRec?>(null)
        private set

    fun loadReliability(pc: String) {
        work(null, { app.core.reliability(pc) }, failed = {
            if (reliability == null) reliability = uniffi.po_mobile.ReliabilityBookRec(emptyList(), emptyList(), emptyList())
        }) { reliability = it }
    }

    /** Creates or changes a pack: its Hugging Face models download on the PC after. */
    fun savePack(pc: String, pack: uniffi.po_mobile.PackRec, saved: () -> Unit) {
        work(null, { app.core.packSave(pc, pack) }) {
            saved()
            loadPacks(pc)
            loadModelChoices(pc)
        }
    }

    fun removePack(pc: String, id: String) {
        work(null, { app.core.packRemove(pc, id) }) { toast = it; loadPacks(pc) }
    }

    /** How the models page sorts its models (one of [ModelSort]), and in which direction. */
    var modelSort by mutableStateOf("name")
    var modelSortDesc by mutableStateOf(false)

    /** The PC's engines, installed or serving (the PC sheet). */
    var engines by mutableStateOf<List<uniffi.po_mobile.EngineRec>?>(null)
        private set

    /** Asking the PC for its engines again: the page shows what it had meanwhile, with a thin bar. */
    var enginesLoading by mutableStateOf(false)
        private set

    /**
     * The engines: at once as the PC last said them (kept on the phone), then as it says them now
     * - its survey takes seconds (versions, GitHub, model folders).
     */
    fun loadEngines(pc: String) {
        enginesLoading = true
        app.io.execute {
            if (engines == null) runCatching { app.core.enginesCached(pc) }.getOrNull()?.let { kept -> ui { if (engines == null) engines = kept } }
            val result = runCatching { app.core.engines(pc) }
            ui {
                result.onSuccess { engines = it }
                enginesLoading = false
            }
        }
    }

    /** Po installs an engine itself (the checked version, or the latest stable with `latest`); followed by [engineTask]. */
    fun engineInstall(pc: String, kind: String, latest: Boolean, started: () -> Unit) {
        work(null, { app.core.engineInstall(pc, kind, latest) }) { started() }
    }

    /** Every release of the engine its makers published (null: GitHub or the PC did not answer). */
    fun engineReleases(pc: String, kind: String, done: (List<uniffi.po_mobile.EngineReleaseRec>?) -> Unit) {
        work(null, { app.core.engineReleases(pc, kind) }, failed = { toast = it.message; done(null) }, done = done)
    }

    /** Po installs this release exactly, in its own folder, and uses it; followed by [engineTask]. */
    fun engineInstallRelease(pc: String, kind: String, release: String, started: () -> Unit) {
        work(null, { app.core.engineInstallRelease(pc, kind, release) }) { started() }
    }

    /** Po installs llama.cpp's newest build (a nightly); followed by [engineTask]. */
    fun engineInstallNewest(pc: String, kind: String, started: () -> Unit) {
        work(null, { app.core.engineInstallNewest(pc, kind) }) { started() }
    }

    /** Where the PC's install stands (`null`: none, or the PC did not answer). */
    fun engineTask(pc: String, kind: String, done: (uniffi.po_mobile.EngineTaskRec?) -> Unit) {
        app.io.execute {
            val task = runCatching { app.core.engineTask(pc, kind) }.getOrNull()
            ui { done(task) }
        }
    }

    /** Uses a version Po installed, or the engine found on the PC again (`folder` null). */
    /** GGUF models on Hugging Face (searched by the PC); null when it failed (said in a toast). */
    fun modelSearch(pc: String, query: String, done: (List<uniffi.po_mobile.ModelFoundRec>?) -> Unit) {
        work(null, { app.core.modelSearch(pc, query) }, failed = { done(null) }, done = done)
    }

    /** Downloads one of them on the PC; [started] when it began. */
    fun modelDownloadFile(pc: String, repo: String, file: String, started: () -> Unit) {
        work(null, { app.core.modelDownloadFile(pc, repo, file) }) { started() }
    }

    /** A model's own settings, as the user set them (null: the PC did not answer). */
    fun modelSettings(pc: String, model: String, done: (List<uniffi.po_mobile.ModelSettingRec>?) -> Unit) {
        app.io.execute {
            val values = runCatching { app.core.modelSettings(pc, model) }.getOrNull()
            ui { done(values) }
        }
    }

    /** Sets one of them ("" : Po decides again); [done] gets whether it was kept. */
    fun modelSettingSet(pc: String, model: String, key: String, value: String, done: (Boolean) -> Unit) {
        work(null, { app.core.modelSettingSet(pc, model, key, value) }, failed = { done(false) }) { toast = it; done(true) }
    }

    /** Tells the PC where an engine it did not find is (a folder holding it, or its executable). */
    fun engineLocate(pc: String, kind: String, path: String) {
        work(null, { app.core.engineLocate(pc, kind, path) }) { toast = it; loadEngines(pc) }
    }

    /** Uses this install of the engine (one of its versions); nothing else changes. */
    fun engineSelect(pc: String, kind: String, path: String) {
        work(null, { app.core.engineSelect(pc, kind, path) }) { toast = it; loadEngines(pc) }
    }

    /** Po's own install of `kind` follows Po's recommended version, or stays as it is. */
    fun engineAutoUpdate(pc: String, kind: String, on: Boolean) {
        work(null, { app.core.engineAutoUpdate(pc, kind, on) }) { toast = it; loadEngines(pc) }
    }

    fun engineUse(pc: String, kind: String, folder: String?) {
        work(null, { app.core.engineUse(pc, kind, folder) }) { toast = it; loadEngines(pc) }
    }

    /** The Studio of the PC (gallery, workflows, models, ComfyUI); null until read. */
    var studio by mutableStateOf<uniffi.po_mobile.StudioRec?>(null)
    private val studioThumbs = android.util.LruCache<String, android.graphics.Bitmap>(80)

    /** Asking the PC for the Studio again: the page shows what it had meanwhile, with a thin bar. */
    var studioLoading by mutableStateOf(false)
        private set

    /** The Studio: at once as the PC last said it (kept on the phone), then as it says it now. */
    fun loadStudio(pc: String) {
        studioLoading = true
        app.io.execute {
            if (studio == null) runCatching { app.core.studioCached(pc) }.getOrNull()?.let { kept -> ui { if (studio == null) studio = kept } }
            val result = runCatching { app.core.studio(pc) }
            ui {
                result.onSuccess { studio = it }.onFailure { error = describe(it) }
                studioLoading = false
            }
        }
    }

    /** The Studio's generation as the cockpit tells it: running, or the last one for an hour after it ended. */
    var cockpitStudio by mutableStateOf<uniffi.po_mobile.StudioLiveRec?>(null)

    /** The Studio generation running (from the Studio or a session), as it goes; null when none. */
    var studioLive by mutableStateOf<uniffi.po_mobile.StudioLiveRec?>(null)
    /** A media to open in the Studio's player once there (a generation's result touched in a session): its path on the PC. */
    var studioFocus by mutableStateOf<String?>(null)

    /** The Studio, on this media: what a session made, its player open on it. */
    fun openStudioAt(path: String) {
        studioFocus = path
        go(Screen.Studio)
    }
    /** Its latest preview image (the generation as it forms). */
    var studioPreview by mutableStateOf<android.graphics.Bitmap?>(null)
    private var studioPreviewSeen = 0u
    private var studioLivePolling = false

    /** Reads where the generation stands; its preview only when a newer one came. */
    fun pollStudioLive(pc: String) {
        if (studioLivePolling) return
        studioLivePolling = true
        val have = studioPreviewSeen
        app.io.execute {
            val result = runCatching { app.core.studioLive(pc, have) }
            val bitmap = result.getOrNull()?.image?.let { runCatching { android.graphics.BitmapFactory.decodeByteArray(it, 0, it.size) }.getOrNull() }
            ui {
                studioLivePolling = false
                result.onSuccess { reply ->
                    val live = reply.live
                    // Another generation: the old preview goes.
                    if (live == null || (studioLive?.job != null && live.job != studioLive?.job) || live.preview < studioPreviewSeen) {
                        studioPreview = null
                        studioPreviewSeen = 0u
                    }
                    if (bitmap != null && live != null) {
                        studioPreview = bitmap
                        studioPreviewSeen = live.preview
                    }
                    studioLive = live
                }
            }
        }
    }

    fun studioThumb(pc: String, path: String, done: (android.graphics.Bitmap?) -> Unit) {
        studioThumbs.get(path)?.let { done(it); return }
        app.io.execute {
            val bitmap = runCatching { app.core.studioThumb(pc, path).let { android.graphics.BitmapFactory.decodeByteArray(it, 0, it.size) } }.getOrNull()
            ui {
                if (bitmap != null) studioThumbs.put(path, bitmap)
                done(bitmap)
            }
        }
    }

    /** A generated file, put in the app's cache to be played; null when the PC cannot give it. */
    fun studioFile(pc: String, path: String, done: (java.io.File?) -> Unit) {
        app.io.execute {
            val file = runCatching {
                java.io.File(app.cacheDir, "studio-${path.hashCode().toUInt()}.${path.substringAfterLast('.')}").apply { if (!exists()) writeBytes(app.core.studioFile(pc, path)) }
            }.getOrNull()
            ui { done(file) }
        }
    }

    fun studioGenerate(pc: String, prompt: String, negative: String?, workflow: String?, image: ByteArray?, name: String, size: Pair<UInt, UInt>?, seconds: UInt?, sound: String?, tuning: uniffi.po_mobile.StudioTuningRec) {
        work(null, { app.core.studioGenerate(pc, prompt, negative, workflow, null, image, name, size?.first, size?.second, seconds, sound, tuning) }) { loadStudio(pc) }
    }

    /** Adds a sound to a video of the gallery (MMAudio, on the PC). */
    fun studioAddSound(pc: String, path: String, sound: String?) {
        work(null, { app.core.studioAddSound(pc, path, sound) }) { toast = app.getString(R.string.st_sound_started); loadStudio(pc) }
    }

    /** Adds a workflow to the Studio (a ComfyUI JSON file from the phone). */
    fun studioImportWorkflow(pc: String, name: String, text: String) {
        work(null, { app.core.studioImportWorkflow(pc, name, text) }) { toast = app.getString(R.string.st_imported, it); loadStudio(pc) }
    }

    /** The models a workflow lacks, and where Po finds them. */
    fun studioSources(pc: String, workflow: String, done: (List<uniffi.po_mobile.StudioSourceRec>?) -> Unit) {
        work(null, { app.core.studioSources(pc, workflow) }, failed = { done(null) }, done = done)
    }

    /** Downloads them on the PC (or one file from an address). */
    fun studioFetchModels(pc: String, workflow: String, file: String?, url: String?, done: () -> Unit) {
        work(null, { app.core.studioFetchModels(pc, workflow, file, url) }) { done() }
    }

    /** What a support request for an engine's version would send. */
    /** Whether an engine's version is supported by Po, and the issue already asking for it. */
    /** An engine's health, checked on the PC now (can take a minute: ComfyUI loads PyTorch). */
    fun engineHealth(pc: String, kind: String, done: (List<uniffi.po_mobile.HealthCheckRec>?) -> Unit) {
        app.io.execute {
            val checks = runCatching { app.core.engineHealth(pc, kind) }
            ui { done(checks.getOrNull()); checks.exceptionOrNull()?.let { toast = it.message } }
        }
    }

    fun supportStatus(pc: String, kind: String, done: (uniffi.po_mobile.SupportStatusRec?) -> Unit) {
        app.io.execute {
            val s = runCatching { app.core.supportStatus(pc, kind) }.getOrNull()
            ui { done(s) }
        }
    }

    fun supportDraft(pc: String, kind: String, done: (uniffi.po_mobile.SupportDraftRec?) -> Unit) {
        work(null, { app.core.supportDraft(pc, kind, "") }, failed = { done(null) }, done = done)
    }

    /** Sends it (a GitHub issue, from the PC). */
    fun supportSend(pc: String, kind: String, extra: String, done: (uniffi.po_mobile.SupportSentRec?) -> Unit) {
        work(null, { app.core.supportSend(pc, kind, extra) }, failed = { done(null) }, done = done)
    }

    /** Po installs ComfyUI (followed with `engineTask(pc, "comfyui")`). */
    fun studioInstallComfy(pc: String, started: () -> Unit) {
        work(null, { app.core.studioInstallComfy(pc) }) { started() }
    }

    /** The Studio uses a ComfyUI Po installed (`folder`), or the user's own again (null). */
    fun studioUseComfy(pc: String, folder: String?) {
        work(null, { app.core.studioUseComfy(pc, folder) }) { loadStudio(pc) }
    }

    fun studioRemove(pc: String, path: String) {
        work(null, { app.core.studioRemove(pc, path) }) { loadStudio(pc) }
    }

    /** The models Po recommends for this PC and can download (`null` while asked, empty when none). */
    fun modelOffers(pc: String, done: (List<uniffi.po_mobile.ModelOfferRec>) -> Unit) {
        app.io.execute {
            val offers = runCatching { app.core.modelOffers(pc) }.getOrDefault(emptyList())
            ui { done(offers) }
        }
    }

    /** Po downloads a recommended model; followed with `engineTask(pc, "model")`. */
    fun modelDownload(pc: String, id: String, quant: String?, started: () -> Unit) {
        work(null, { app.core.modelDownload(pc, id, quant) }) { started() }
    }

    fun engineRemove(pc: String, kind: String, folder: String) {
        work(null, { app.core.engineRemove(pc, kind, folder) }) { toast = it; loadEngines(pc) }
    }

    fun refreshUsage(targetPc: String? = null) {
        val pc = targetPc ?: hardwarePc ?: open?.first ?: pcs.firstOrNull { it.reachable }?.id ?: return
        app.io.execute {
            val result = runCatching { app.core.usage(pc) }
            ui { result.onSuccess { usage = it } }
        }
    }

    // A newer app in Po's latest release, and its download under way (0 to 1).
    var appUpdate by mutableStateOf<AppUpdate?>(null)
    var updateProgress by mutableStateOf<Float?>(null)

    /** Looks for a newer app, in a release build (a debug one is signed with another key, and
     *  checks only against a test server, see UPDATE_API). */
    fun checkAppUpdate() {
        if (BuildConfig.DEBUG && BuildConfig.UPDATE_API.isEmpty()) return
        app.io.execute {
            val found = runCatching { Updater.latest() }.getOrNull()
            ui { appUpdate = found?.takeIf { Updater.newer(it.version, BuildConfig.VERSION_NAME) } }
        }
    }

    /** Downloads the update and hands it to Android's installer, which asks the user. */
    fun installAppUpdate() {
        val update = appUpdate ?: return
        if (updateProgress != null) return
        if (android.os.Build.VERSION.SDK_INT >= 26 && !app.packageManager.canRequestPackageInstalls()) {
            // Android asks once to let this app install updates; then the button works.
            toast = app.getString(R.string.update_allow)
            app.startActivity(
                android.content.Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, android.net.Uri.parse("package:${app.packageName}"))
                    .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
            )
            return
        }
        updateProgress = 0f
        app.io.execute {
            val result = runCatching { Updater.download(app, update) { p -> ui { updateProgress = p } } }
            ui {
                updateProgress = null
                result.onSuccess { runCatching { Updater.install(app, it) }.onFailure { e -> toast = app.getString(R.string.update_failed, e.message ?: "") } }
                    .onFailure { toast = app.getString(R.string.update_failed, it.message ?: "") }
            }
        }
    }

    // Reading answers aloud, on the phone.
    private var tts: TextToSpeech? = null
    private var ttsReady = false
    var speaking by mutableStateOf<String?>(null)

    val stack = mutableStateListOf<Screen>(Screen.Home)
    val screen: Screen get() = stack.last()
    var inForeground = true

    private fun ui(block: () -> Unit) {
        main.post(block)
    }

    /** Runs a call of the core off the main thread; its result (or its error) comes back on it. */
    private fun <T> work(label: String?, call: () -> T, failed: (Throwable) -> Unit = {}, done: (T) -> Unit = {}) {
        if (label != null) busyText = label
        app.io.execute {
            val result = runCatching(call)
            ui {
                if (label != null && busyText == label) busyText = null
                result.onSuccess(done).onFailure {
                    android.util.Log.w("Po", "call failed", it)
                    error = describe(it)
                    // A sign-in that failed gives its button back.
                    signIn = null
                    failed(it)
                }
            }
        }
    }

    fun describe(e: Throwable): String = when (e) {
        is CoreException.Network -> app.getString(R.string.error_network, e.reason)
        is CoreException.Unreachable -> app.getString(R.string.error_unreachable, e.reason)
        is CoreException.Refused -> app.getString(R.string.error_refused)
        is CoreException.Pc -> e.reason
        is CoreException.Denied -> app.getString(R.string.error_denied)
        is CoreException.Expired -> app.getString(R.string.error_expired)
        is CoreException.SignedOut -> app.getString(R.string.error_signed_out)
        else -> e.message ?: e.toString()
    }

    /** The first start was gone through (or passed): it opens again only from Settings. */
    fun welcomeDone() = prefs.edit().putBoolean("welcome.done", true).apply()

    /**
     * Opens the first start once, on a PC with no model yet (a user already set up is not
     * stopped by it): the models are asked first.
     */
    fun offerWelcome(pc: String) {
        if (prefs.getBoolean("welcome.done", false) || stack.lastOrNull() == Screen.Welcome) return
        app.io.execute {
            val models = runCatching { app.core.models(pc) }.getOrNull() ?: return@execute
            ui { if (models.isEmpty() && !prefs.getBoolean("welcome.done", false) && stack.lastOrNull() == Screen.Home) go(Screen.Welcome) }
        }
    }

    fun go(screen: Screen) {
        stack.add(screen)
    }

    fun back(): Boolean {
        if (menu != null) {
            menuBack()
            return true
        }
        if (stack.size <= 1) return false
        val left = stack.removeAt(stack.size - 1)
        if (left is Screen.Conversation) {
            closeConversation()
            // Back on a conversation that was under it (the session a Po Labs trial was opened
            // from): it is followed again. Before, the screen kept the trial's rows and nothing
            // seemed to happen.
            (stack.lastOrNull() as? Screen.Conversation)?.let { under ->
                resetConversation(under.pc, under.key)
                follow(under.pc, under.key)
            }
        }
        return true
    }

    fun chooseTheme(value: AppTheme) {
        theme = value
        prefs.edit().putString("theme", value.key).apply()
    }

    fun chooseAppearance(value: Appearance) {
        appearance = value
        prefs.edit().putString("appearance", value.key).apply()
    }

    fun chooseVerbosity(value: Verbosity) {
        verbosity = value
        prefs.edit().putString("verbosity", value.key).apply()
    }

    fun chooseLanguage(value: AppLanguage) {
        language = value
        prefs.edit().putString("language", value.code).apply()
    }

    fun start() {
        checkAppUpdate()
        work(app.getString(R.string.busy_starting), { app.core.resume() }, failed = {
            // Offline at launch (a phone waking up, no network yet): said, then tried again,
            // instead of an empty screen claiming there is no PC on the account.
            if (it is CoreException.Network || it is CoreException.Unreachable) {
                // Said once, in the page: the banner would repeat it in technical terms.
                error = null
                pcsError = app.getString(R.string.offline)
                val wait = (3000L shl pcsRetry.coerceAtMost(3)).coerceAtMost(30_000L)
                pcsRetry++
                main.postDelayed({ start() }, wait)
            }
        }) { login ->
            pcsError = null
            pcsRetry = 0
            account = login
            if (login == null) {
                stack.clear(); stack.add(Screen.SignIn)
            } else {
                refresh()
            }
        }
    }

    // Signing in: the same GitHub account as in Po on the PC is the pairing.
    fun beginSignIn() {
        work(app.getString(R.string.busy_github), { app.core.signInStart() }) { code ->
            signIn = code
            work(null, { app.core.signInWait() }) { login ->
                signIn = null
                account = login
                stack.clear(); stack.add(Screen.Home)
                refresh()
            }
        }
    }

    fun signOut() {
        work(app.getString(R.string.busy_signing_out), { app.core.signOut() }) {
            account = null
            pcs = emptyList(); projects.clear(); links.clear(); closeConversation()
            stack.clear(); stack.add(Screen.SignIn)
            app.stopService(Intent(app, LinkService::class.java))
        }
    }

    fun refresh() {
        refreshing = true
        app.io.execute {
            val result = runCatching { app.core.pcs() }
            ui {
                refreshing = false
                result.onSuccess { list ->
                    pcsError = null
                    pcsRetry = 0
                    pcs = list.pcs; ready = list.ready
                    // Each PC that can be reached: its projects.
                    list.pcs.filter { it.reachable }.forEach { loadProjects(it.id) }
                }.onFailure {
                    pcsError = if (it is CoreException.Network) app.getString(R.string.offline) else describe(it)
                    // Again in 3, 6, 12… up to 30 s while nothing is listed: the network often
                    // comes back on its own (a phone waking up, a tunnel).
                    if (pcs.isEmpty()) {
                        val wait = (3000L shl pcsRetry.coerceAtMost(3)).coerceAtMost(30_000L)
                        pcsRetry++
                        main.postDelayed({ if (pcsError != null && !refreshing) refresh() }, wait)
                    }
                }
            }
        }
    }

    fun loadProjects(pc: String) = readProjects(pc, quiet = false)

    /** The same read without the spinner, for the regular look while a screen is shown; skipped
     *  while the previous one has not answered (a slow link does not pile requests up). */
    fun refreshProjects(pc: String) = readProjects(pc, quiet = true)

    private val projectsAsked = mutableSetOf<String>()

    private fun readProjects(pc: String, quiet: Boolean) {
        if (quiet && pc in projectsAsked) return
        projectsAsked += pc
        if (!quiet) projectsLoading[pc] = true
        app.io.execute {
            val result = runCatching { app.core.projects(pc) }
            ui {
                projectsAsked -= pc
                if (!quiet) projectsLoading[pc] = false
                result.onSuccess {
                    projects[pc] = it
                    // A project's own name for the lists that only have its folder (a remote one's anchor).
                    it.forEach { p -> dev.po.remote.ui.ProjectNames.known[p.path.trimEnd('\\', '/').lowercase()] = p.name }
                    // A model loading for a session on a PC shows before that session is opened
                    // (started from the terminal); an open session says it itself.
                    if (open == null) globalLoading = projects.values.flatten().firstNotNullOfOrNull { p -> p.loading }
                }
            }
        }
    }

    /** Adds a folder of the PC to its projects (made first with `create`); the list is read again. */
    fun projectAdd(pc: String, path: String, name: String?, create: Boolean, git: Boolean, done: () -> Unit = {}) {
        work(app.getString(R.string.busy_opening), { app.core.projectAdd(pc, path, name, create, git) }) {
            loadProjects(pc)
            done()
        }
    }

    fun projectEdit(pc: String, path: String, name: String?, color: String?, icon: String?) {
        work(null, { app.core.projectEdit(pc, path, name, color, icon) }) { loadProjects(pc) }
    }

    fun projectRemove(pc: String, path: String) {
        work(null, { app.core.projectRemove(pc, path) }) { loadProjects(pc) }
    }

    /** The folders in `path` on the PC, or where to start. */
    /** Po's identities on the PC. */
    fun identities(pc: String, done: (List<uniffi.po_mobile.IdentityRec>) -> Unit) {
        work(null, { app.core.identities(pc) }, failed = { done(emptyList()) }, done = done)
    }

    /** Adds an identity (`id` null) or changes one; `done` gets its id. */
    fun identitySave(pc: String, id: String?, label: String, user: String, key: String?, password: String?, failed: (String) -> Unit, done: (String) -> Unit) {
        app.io.execute {
            val result = runCatching { app.core.identitySave(pc, id, label, user, key, password) }
            ui { result.fold(onSuccess = done, onFailure = { failed(it.message ?: "") }) }
        }
    }

    fun identityRemove(pc: String, id: String, done: () -> Unit) {
        work(null, { app.core.identityRemove(pc, id) }) { done() }
    }

    /** Po's keychain on the PC. */
    fun keys(pc: String, done: (List<uniffi.po_mobile.KeyRec>) -> Unit) {
        work(null, { app.core.keys(pc) }, failed = { done(emptyList()) }, done = done)
    }

    /** Adds a private key (its text from the phone, or a file of the PC); `null` when it is not one. */
    fun keyImport(pc: String, label: String, text: String?, path: String?, passphrase: String?, done: (uniffi.po_mobile.KeyImportRec?) -> Unit) {
        app.io.execute {
            val result = runCatching { app.core.keyImport(pc, label, text, path, passphrase) }
            ui {
                result.exceptionOrNull()?.let { toast = it.message }
                done(result.getOrNull())
            }
        }
    }

    fun keyRemove(pc: String, id: String, done: () -> Unit) {
        work(null, { app.core.keyRemove(pc, id) }) { done() }
    }

    /** The PC's folders and its files that may be private keys (`~/.ssh` when `path` is null). */
    fun browseKeys(pc: String, path: String?, done: (List<uniffi.po_mobile.PlaceRec>) -> Unit) {
        work(null, { app.core.browseKeys(pc, path) }, failed = { done(emptyList()) }, done = done)
    }

    fun browse(pc: String, path: String?, images: Boolean = false, done: (List<uniffi.po_mobile.PlaceRec>) -> Unit) {
        work(null, { app.core.browse(pc, path, images) }, failed = { done(emptyList()) }, done = done)
    }

    /** A project's icon or background (`kind`): `bytes` from the phone, `source` on the PC, or neither to take it off. `done` gets the PC's answer ("512x512 800x600"). */
    fun projectImage(pc: String, path: String, kind: String, name: String, bytes: ByteArray?, source: String?, done: (String) -> Unit) {
        work(null, { app.core.projectImage(pc, path, kind, name, bytes, source) }) {
            loadProjects(pc)
            done(it)
        }
    }

    /** An image kept on the PC at `path` (absolute: a project's icon or background), whatever conversation is open. */
    fun imageAt(pc: String, path: String, done: (Any?) -> Unit) {
        images.get(path)?.let { done(it); return }
        app.io.execute {
            val shown = runCatching { decodeImage(app.core.image(pc, "", path), path.endsWith(".gif", ignoreCase = true)) }.getOrNull()
            ui {
                if (shown != null) images.put(path, shown)
                done(shown)
            }
        }
    }

    /** Connects a network share on the PC; `done` gets its path. */
    fun shareConnect(pc: String, path: String, user: String?, password: String?, remember: Boolean, failed: () -> Unit, done: (String) -> Unit) {
        work(null, { app.core.shareConnect(pc, path, user, password, remember) }, failed = { failed() }, done = done)
    }

    /** What the PC reads of an address (Auto mode) and what the machine offers; `null` when the PC could not say. */
    fun remoteProbe(pc: String, address: String, done: (uniffi.po_mobile.RemoteProbeRec?) -> Unit) {
        app.io.execute {
            val probe = runCatching { app.core.remoteProbe(pc, address) }.getOrNull()
            ui { done(probe) }
        }
    }

    /** The PC connects to a remote folder (and adds it as a project with `add`); the state says what to ask the user next. */
    fun remoteConnect(
        pc: String, spec: uniffi.po_mobile.RemoteSpecRec, secret: String?, remember: Boolean, trust: String?, add: Boolean, name: String?,
        failed: () -> Unit, done: (uniffi.po_mobile.RemoteStateRec) -> Unit,
    ) {
        work(null, { app.core.remoteConnect(pc, spec, secret, remember, trust, add, name) }, failed = { failed() }) {
            if (it.project != null) loadProjects(pc)
            done(it)
        }
    }

    /** The folders of a remote machine in `path` (its home without), `..` first. */
    fun remoteBrowse(pc: String, spec: uniffi.po_mobile.RemoteSpecRec, path: String?, done: (List<uniffi.po_mobile.PlaceRec>) -> Unit) {
        work(null, { app.core.remoteBrowse(pc, spec, path) }, failed = { done(emptyList()) }, done = done)
    }

    fun openProject(pc: String, project: ProjectRec) {
        sessions = emptyList()
        go(Screen.Project(pc, project.path, project.name))
        loadSessions(pc, project.path)
    }

    private var sessionsAsked = false

    /** Reads the list again without the spinner: a quiet look at what changed on the PC. Skipped
     *  while the previous look has not answered. */
    fun refreshSessions(pc: String, path: String) {
        if (sessionsAsked) return
        sessionsAsked = true
        app.io.execute {
            val result = runCatching { app.core.sessions(pc, path) }
            ui {
                sessionsAsked = false
                result.onSuccess { if ((screen as? Screen.Project)?.let { it.pc == pc && it.path == path } == true) sessions = it }
            }
        }
    }

    fun loadSessions(pc: String, path: String) {
        sessionsLoading = true
        work(null, { app.core.sessions(pc, path) }, failed = { sessionsLoading = false }) {
            sessions = it
            sessionsLoading = false
        }
    }

    /** Removes a saved session from the PC's lists (it goes to the PC's bin of sessions). */
    fun forget(pc: String, session: SessionRec) {
        val saved = session.savedId ?: return
        work(null, { app.core.forget(pc, saved) }) { text ->
            sessions = sessions.filter { it.key != session.key }
            toast = text
        }
    }

    fun openConversation(pc: String, key: String) {
        closeConversation()
        resetConversation(pc, key)
        go(Screen.Conversation(pc, key))
        follow(pc, key)
    }

    private fun resetConversation(pc: String, key: String) {
        open = pc to key
        draft = drafts.remove(key) ?: ""
        rows.clear(); status = null; running = false; approval = null; question = null; setAside = emptySet(); closed = false
        subagents = emptyList(); loading = true
        menu = null; menuLine = null
        attachments.clear()
    }

    private fun follow(pc: String, key: String) {
        app.io.execute { app.core.open(pc, key) }
        // Po Labs' own session is followed, not driven: it takes no command. A saved conversation
        // has none until it is resumed (it is followed again then, under its live key).
        if (!key.startsWith("labs:") && !key.startsWith("saved:")) work(null, { app.core.commands(pc, key) }) { commands = it }
        // Kept connected while the app is in the background, to hear the end of a turn.
        app.startForegroundService(Intent(app, LinkService::class.java))
    }

    fun closeConversation() {
        val (pc, key) = open ?: return
        open = null
        // What was being typed stays with its conversation, not with the next one opened.
        if (draft.isNotBlank()) drafts[key] = draft else drafts.remove(key)
        draft = ""
        stopSpeaking()
        if (!key.startsWith(OPENING)) app.io.execute { app.core.closeView(pc, key) }
    }

    /**
     * A new session: its screen opens at once, loading while the PC starts it, and everything can
     * be done there before any message (a setting, a command).
     */
    /**
     * Tries the change of Po Labs on trial: the PC opens a session on the change's build, in a
     * folder of its own, which starts the test at once; its screen opens here.
     */
    fun labsTest(pc: String) {
        closeConversation()
        val pending = OPENING + "Po Labs"
        resetConversation(pc, pending)
        go(Screen.Conversation(pc, pending))
        work(null, { app.core.labsTest(pc) }, failed = {
            if (open == pc to pending) back()
        }) { key ->
            if (open != pc to pending) return@work
            val at = stack.indexOfLast { it is Screen.Conversation && it.key == pending }
            if (at >= 0) stack[at] = Screen.Conversation(pc, key)
            open = pc to key
            follow(pc, key)
        }
    }

    // The cockpit: every session of the PC (what waits for the user, what works) and the machine.
    var allSessions by mutableStateOf<List<uniffi.po_mobile.SessionRec>>(emptyList())
    private var cockpitAsked = false
    private val withoutCockpit = mutableMapOf<String, Long>()

    /** Reads the PC's sessions and its use again, quietly (the cockpit asks every few seconds). */
    /**
     * Follows the PC's cockpit while the screen shows it: the PC answers as soon as a session,
     * Po Labs or a model's load changes (the gauges every few seconds) - one request instead of
     * three every three seconds. A PC without it (an older Po) is asked as before.
     */
    suspend fun followCockpit(pc: String) {
        var stamp: String? = null
        var failures = 0
        while (true) {
            // An older Po closes the link on a request it does not know: not asked again and again.
            if (System.currentTimeMillis() < (withoutCockpit[pc] ?: 0L)) {
                refreshCockpit(pc)
                refreshLabs(pc, quiet = true)
                kotlinx.coroutines.delay(3000)
                continue
            }
            val since = stamp
            val got = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { runCatching { app.core.cockpit(pc, since) } }
            got.onSuccess { c ->
                failures = 0
                stamp = c.stamp
                allSessions = c.sessions.filter { it.live || !isLabsFolder(it.project) }
                usage = c.usage
                labsOverview = c.labs
                cockpitStudio = c.studio
            }.onFailure {
                stamp = null
                failures++
                // The PC answers the older requests but not this one: it is an older Po. Asked
                // again later, it may have updated itself meanwhile.
                if (failures >= 2) {
                    val answers = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { runCatching { app.core.sessions(pc, null) }.isSuccess }
                    if (answers) withoutCockpit[pc] = System.currentTimeMillis() + 10 * 60_000L
                }
                refreshCockpit(pc)
                refreshLabs(pc, quiet = true)
                val load = usage?.load
                kotlinx.coroutines.delay(if (load != null && !load.done && load.error == null) 1000 else 3000)
            }
        }
    }

    fun refreshCockpit(pc: String) {
        if (cockpitAsked) return
        cockpitAsked = true
        app.io.execute {
            val sessions = runCatching { app.core.sessions(pc, null) }
            val used = runCatching { app.core.usage(pc) }
            ui {
                cockpitAsked = false
                // Po Labs' own sessions (its workspace, the trials' folders) live in Po Labs, not here.
                sessions.onSuccess { list -> allSessions = list.filter { it.live || !isLabsFolder(it.project) } }
                used.onSuccess { usage = it }
            }
        }
    }

    /**
     * The next conversation at work (writing, or waiting for the user) after the open one, or the
     * previous one: the PC's list is asked first, so that it is the one of now.
     */
    fun nextActiveConversation(pc: String, forward: Boolean) {
        val current = open?.second ?: return
        app.io.execute {
            val list = runCatching { app.core.sessions(pc, null) }.getOrNull() ?: return@execute
            ui {
                allSessions = list.filter { it.live || !isLabsFolder(it.project) }
                val active = allSessions.filter { it.busy || it.approval != null || it.question != null || it.key == current }
                val at = active.indexOfFirst { it.key == current }
                val next = when {
                    active.size < 2 -> null
                    at < 0 -> active.first()
                    forward -> active[(at + 1) % active.size]
                    else -> active[(at - 1 + active.size) % active.size]
                }
                if (next == null) toast = app.getString(R.string.no_other_active) else {
                    back()
                    openConversation(pc, next.key)
                }
            }
        }
    }

    /** Answers a session from the cockpit (an approval), without opening it. */
    fun answerIn(pc: String, key: String, input: InputRec) {
        work(null, { app.core.send(pc, key, input) }) {
            toast = it
            refreshCockpit(pc)
        }
    }

    // Po Labs, as a space of its own: its notebook, what it does, the sessions to follow.
    var labsOverview by mutableStateOf<uniffi.po_mobile.LabsOverviewRec?>(null)

    /** The models measured on the PC (Po's benchmarks); null until read. */
    var benches by mutableStateOf<uniffi.po_mobile.BenchesRec?>(null)

    fun loadBenches(pc: String) {
        app.io.execute {
            val result = runCatching { app.core.benches(pc) }
            ui { result.onSuccess { benches = it }.onFailure { error = describe(it) } }
        }
    }

    /** Measures the local model loaded on the PC; the page follows it. */
    fun benchRun(pc: String) {
        work(null, { app.core.benchRun(pc, null) }) { loadBenches(pc) }
    }

    /** Where the optimization of a model's settings stands on a PC ([optimizePc]); null: none run yet. */
    var optimize by mutableStateOf<uniffi.po_mobile.OptimizeRec?>(null)
    private var optimizePc by mutableStateOf<String?>(null)

    /** The optimization read from this PC: another PC's run is never shown nor stopped here. */
    fun optimizeFor(pc: String): uniffi.po_mobile.OptimizeRec? = optimize?.takeIf { optimizePc == pc }

    fun loadOptimize(pc: String) {
        app.io.execute {
            val result = runCatching { app.core.optimizeState(pc) }
            ui {
                result.onSuccess { optimize = it; optimizePc = pc }
                    // A failed read of another PC: its run is not left in place (a failed read of
                    // the same one keeps the last good state).
                    .onFailure { if (optimizePc != pc) { optimize = null; optimizePc = pc } }
            }
        }
    }

    /** Forgets the run shown for this PC (a new one is set up). */
    fun optimizeForget(pc: String) {
        if (optimizePc == pc) optimize = null
    }

    /** Whether the run read from this PC is the one of [model] (as the page was opened for it):
     *  by the model's own name, or the one it was asked under (a session's name for it). */
    fun optimizeIsFor(pc: String, model: String): Boolean {
        val run = optimizeFor(pc) ?: return false
        return run.running || run.model.equals(model, ignoreCase = true) || run.asked.equals(model, ignoreCase = true)
    }

    fun optimizeStart(pc: String, model: String, context: UInt, full: Boolean, vision: Boolean = false) {
        work(null, { app.core.optimizeStart(pc, model, context, full, vision) }) { loadOptimize(pc) }
    }

    /** The optimization kept for a model on a PC, read on demand (a page, a model's card). */
    fun optimizeSaved(pc: String, model: String, done: (uniffi.po_mobile.OptimizeRec?) -> Unit) {
        app.io.execute {
            val result = runCatching { app.core.optimizeSaved(pc, model) }
            ui { done(result.getOrNull()) }
        }
    }

    fun optimizeApplySaved(pc: String, model: String, done: () -> Unit) {
        work(null, { app.core.optimizeApplySaved(pc, model) }) { toast = it; done() }
    }

    /** The kept best measured again on the engine build used now; followed like a run. */
    fun optimizeCheck(pc: String, model: String) {
        work(null, { app.core.optimizeCheck(pc, model) }) { loadOptimize(pc) }
    }

    /** Back to the engine version the model was optimized with. */
    fun optimizeEngineBack(pc: String, model: String, done: () -> Unit) {
        work(null, { app.core.optimizeEngineBack(pc, model) }) { toast = it; done() }
    }

    fun optimizeApply(pc: String) {
        work(null, { app.core.optimizeApply(pc) }) { toast = it; loadOptimize(pc) }
    }

    /** The optimizations kept on a PC ([optimizationsPc]), the latest first; null while asked. */
    var optimizations by mutableStateOf<List<uniffi.po_mobile.OptimizeRec>?>(null)
        private set
    private var optimizationsPc by mutableStateOf<String?>(null)

    fun optimizationsFor(pc: String): List<uniffi.po_mobile.OptimizeRec>? = optimizations?.takeIf { optimizationsPc == pc }

    fun loadOptimizations(pc: String) {
        app.io.execute {
            val result = runCatching { app.core.optimizations(pc) }
            ui { result.onSuccess { optimizations = it; optimizationsPc = pc } }
        }
    }

    fun optimizeCancel(pc: String) {
        work(null, { app.core.optimizeCancel(pc) }) { loadOptimize(pc) }
    }
    var labsPc by mutableStateOf<String?>(null)
    var labsLoading by mutableStateOf(false)
    private var labsAsked = false

    /** Reads Po Labs again on [pc] (the first reachable PC by default); quiet: no spinner. */
    fun refreshLabs(pc: String? = null, quiet: Boolean = false) {
        val target = pc ?: labsPc ?: pcs.firstOrNull { it.reachable }?.id ?: return
        if (labsAsked) return
        labsAsked = true
        labsPc = target
        if (!quiet) labsLoading = true
        app.io.execute {
            val result = runCatching { app.core.labs(target) }
            ui {
                labsAsked = false
                labsLoading = false
                result.onSuccess { labsOverview = it }.onFailure { if (!quiet) error = describe(it) }
            }
        }
    }

    /** An action on Po Labs from its screen: the order of the ideas at once, the rest by the
     *  session holding Po Labs. What the PC said shows briefly, then Po Labs is read again. */
    fun labsAct(action: String, id: UInt? = null, text: String? = null) {
        val pc = labsPc ?: return
        app.io.execute {
            val result = runCatching { app.core.labsAct(pc, action, id, text) }
            ui {
                result.onSuccess { toast = it }.onFailure { error = describe(it) }
                refreshLabs(pc, quiet = true)
            }
        }
    }

    /** Follows Po Labs' session live (`labs:<pid>`), or reads one it saved (`saved:<id>`). */
    fun openLabsSession(key: String) {
        val pc = labsPc ?: return
        openConversation(pc, if (key.startsWith("labs:") || key.startsWith("saved:") || key.startsWith("live:")) key else "saved:$key")
    }

    /** Tries a change set aside, on its own build, in a session of its own. */
    /** A new conversation from the open one: the user's first `users` messages and their answers, copied on the PC; it opens, with `draft` in its input (a message branched from, to send as it is or changed). */
    fun fork(users: Int, draft: String? = null) {
        val (pc, key) = open ?: return
        work(null, { app.core.fork(pc, key, users.toUInt()) }) { branch ->
            openConversation(pc, branch)
            if (draft != null) this.draft = draft
            toast = app.getString(R.string.fork_done)
        }
    }

    /** A message typed elsewhere than the input (an edited message sent as the next one). */
    fun sendText(text: String) {
        if (text.isBlank()) return
        send(InputRec.Prompt(text))
    }

    /**
     * The conversation goes back to the user's message number `users` (from 0): it and everything
     * after it taken out, the files changed since put back (`undo`) or kept. Then `send` goes as
     * the message from there, or, without it, `draft` waits in the input.
     */
    fun rewindTo(users: Int, hash: String, undo: Boolean, send: String?, draft: String?) {
        send(InputRec.Command("/rewind to $users ${if (undo) "undo" else "keep"} $hash")) {
            if (send != null) send(InputRec.Prompt(send)) else if (draft != null) this.draft = draft
        }
    }

    /** The message whose turn failed goes again, as it was. Never done without the user. */
    fun resend(users: Int, hash: String) {
        send(InputRec.Command("/rewind to $users keep $hash send"))
    }

    fun labsTestParked(head: String) {
        val pc = labsPc ?: return
        closeConversation()
        val pending = OPENING + "Po Labs"
        resetConversation(pc, pending)
        go(Screen.Conversation(pc, pending))
        work(null, { app.core.labsTestParked(pc, head) }, failed = {
            if (open == pc to pending) back()
        }) { key ->
            if (open != pc to pending) return@work
            val at = stack.indexOfLast { it is Screen.Conversation && it.key == pending }
            if (at >= 0) stack[at] = Screen.Conversation(pc, key)
            open = pc to key
            follow(pc, key)
        }
    }

    /** A new session in `project`; `prompt` its first message (sent as the user's). */
    fun newSession(pc: String, project: String, prompt: String? = null) {
        closeConversation()
        val pending = OPENING + project
        resetConversation(pc, pending)
        go(Screen.Conversation(pc, pending))
        work(null, { app.core.newSession(pc, project, prompt) }, failed = {
            if (open == pc to pending) back()
        }) { key ->
            if (open != pc to pending) {
                // Left meanwhile: the session stays open on the PC, nothing to follow.
                return@work
            }
            val at = stack.indexOfLast { it is Screen.Conversation && it.key == pending }
            if (at >= 0) stack[at] = Screen.Conversation(pc, key)
            open = pc to key
            follow(pc, key)
        }
    }

    fun openSaved(pc: String, session: SessionRec) {
        // A saved session is read as it was, until the user writes in it (then it opens again).
        openConversation(pc, session.key)
    }

    fun resumeSaved(pc: String, saved: String, then: (String) -> Unit = {}) {
        work(app.getString(R.string.busy_opening), { app.core.resumeSession(pc, saved) }) { key ->
            if (stack.lastOrNull() is Screen.Conversation) stack.removeAt(stack.size - 1)
            openConversation(pc, key)
            then(key)
        }
    }

    fun send(input: InputRec, after: (String) -> Unit = {}) {
        val (pc, key) = open ?: return
        if (key.startsWith(OPENING)) {
            toast = app.getString(R.string.still_opening)
            return
        }
        work(null, { app.core.send(pc, key, input) }, done = after)
    }

    /**
     * Frees the model on the PC: the same `/model unload` as typed on the keyboard. What is
     * shown is the PC's own answer, never a success invented here. With no session open (the
     * hardware sheet), one of that PC's live sessions carries the command; with none, the app
     * says so instead of pretending.
     */
    fun unloadModel(pc: String? = null) {
        fun said(text: String) { toast = text }
        val (openPc, key) = open ?: Pair(null, null)
        val target = pc ?: openPc ?: hardwarePc ?: pcs.firstOrNull { it.reachable }?.id
        if (target == null) {
            toast = app.getString(R.string.no_session)
            return
        }
        // The open session unloads its own model: it saves the conversation first, so it comes
        // back in seconds at the next message.
        if (openPc != null && target == openPc && key != null && !key.startsWith(OPENING)) {
            send(InputRec.Command("/model unload")) { said(it) }
            return
        }
        // Otherwise the PC frees its model itself, session or not: before, with no session open
        // (a model kept loaded after leaving Po) the button only said "no session".
        work(null, { app.core.unload(target, null, null) }, done = { said(it); refreshUsage(target) })
    }

    /** Unloads one of the models loaded on the PC (not the open session's: see [unloadModel]). */
    fun unloadLoaded(pc: String?, model: uniffi.po_mobile.LoadedModelRec) {
        val target = pc ?: hardwarePc ?: pcs.firstOrNull { it.reachable }?.id ?: return
        work(null, { app.core.unload(target, model.port, model.id) }, failed = { toast = it.message }, done = { toast = it; refreshUsage(target) })
    }

    /** What the input holds, sent: a command (its menu first), or a message with its files. */
    fun submit() {
        val typed = draft.trim()
        val mentions = attachments.joinToString(" ") { it.mention }
        val text = listOf(typed, mentions).filter { it.isNotEmpty() }.joinToString("\n")
        if (text.isEmpty()) return
        val (pc, key) = open ?: return
        if (key.startsWith(OPENING)) {
            toast = app.getString(R.string.still_opening)
            return
        }
        draft = ""
        attachments.clear()
        sent += 1
        val command = typed.startsWith("/") && mentions.isEmpty()
        // A saved session opens again (without a terminal) for the message to go in.
        if (key.startsWith("saved:")) {
            resumeSaved(pc, key.removePrefix("saved:")) { if (command) command(typed) else send(InputRec.Prompt(text)) }
            return
        }
        if (command) command(typed) else send(InputRec.Prompt(text))
    }

    /** A command: its menu when it needs a choice, else it runs and says what it did. */
    fun command(line: String) {
        val (pc, key) = open ?: return
        if (key.startsWith(OPENING) || key.startsWith("saved:")) {
            toast = app.getString(R.string.still_opening)
            return
        }
        menuLoading = true
        app.io.execute {
            val result = runCatching { app.core.menu(pc, key, line) }
            ui {
                menuLoading = false
                val found = result.getOrNull()
                if (found != null && found.items.isNotEmpty()) {
                    menu = found
                    menuLine = line
                } else {
                    menu = null
                    menuLine = null
                    // What it said shows in the conversation, as its report: no pop-up.
                    send(InputRec.Command(line))
                }
            }
        }
    }

    /** A live menu is asked again: what it shows changes by itself. */
    fun refreshMenu() {
        val line = menuLine ?: return
        val (pc, key) = open ?: return
        if (menu?.live != true || menuLoading) return
        app.io.execute {
            val result = runCatching { app.core.menu(pc, key, line) }
            ui {
                val found = result.getOrNull() ?: return@ui
                // Closed or replaced meanwhile: nothing to refresh.
                if (menuLine == line && menu != null) menu = found
            }
        }
    }

    fun closeMenu() {
        menu = null
        menuLine = null
    }

    /** Back from a menu: to the menu above it, or closed. */
    fun menuBack() {
        val back = menu?.back
        closeMenu()
        if (back != null) command(back)
    }

    fun chooseMenuItem(action: String, line: String, then: String?) {
        closeMenu()
        when (action) {
            "fill" -> draft = line
            "show" -> send(InputRec.Command(line)) {
                if (then != null) command(then)
            }
            else -> {
                if (then == null) {
                    command(line)
                } else {
                    // The screen comes back once its command has run: the user sees the change.
                    send(InputRec.Command(line)) { command(then) }
                }
            }
        }
    }

    fun closeSession(unloadModel: Boolean = false) {
        val (pc, key) = open ?: return
        if (unloadModel) {
            send(InputRec.Command("/model unload")) {
                work(null, { app.core.closeSession(pc, key) }) { back() }
            }
        } else {
            work(null, { app.core.closeSession(pc, key) }) { back() }
        }
    }

    // Stop, pause, the messages waiting.

    fun stop() = send(InputRec.Interrupt)
    fun pause() = send(InputRec.Pause)
    fun resume() = send(InputRec.Resume)
    fun unqueue(index: Int) = send(InputRec.Unqueue(index.toUInt()))
    fun requeue(index: Int, text: String) = send(InputRec.Requeue(index.toUInt(), text))

    // Files: sent to the session's folder on the PC, then mentioned in the message.

    fun attach(uri: Uri) {
        val (pc, key) = open ?: return
        if (key.startsWith(OPENING)) {
            toast = app.getString(R.string.still_opening)
            return
        }
        uploading += 1
        app.io.execute {
            val result = runCatching {
                val file = Uploads.read(app, uri)
                Attachment(file.name, app.core.upload(pc, key, file.name, file.bytes), file.image)
            }
            ui {
                uploading -= 1
                result.onSuccess { attachments.add(it) }.onFailure { error = describe(it) }
            }
        }
    }

    // Images of the conversation: fetched from the PC once, kept while the app runs.
    // Images of the conversation: fetched from the PC once, kept while the app runs. An animated
    // GIF is kept whole, with its frames; the rest are one static bitmap.
    private val images = android.util.LruCache<String, Any>(24)

    /** The image at [path] (a row of kind IMAGE), reduced to what a phone screen shows; null
     *  when the PC cannot give it. An animated GIF is given as an `ImageDrawable` that plays. */
    fun image(path: String, done: (Any?) -> Unit) {
        images.get(path)?.let { done(it); return }
        val (pc, key) = open ?: return done(null)
        app.io.execute {
            val shown = runCatching {
                val bytes = app.core.image(pc, key, path)
                if (isVideo(path)) {
                    // A video is played from a file of the app's cache, kept while the app runs.
                    java.io.File(app.cacheDir, "video-${path.hashCode().toUInt()}.${path.substringAfterLast('.')}").apply { writeBytes(bytes) }
                } else {
                    decodeImage(bytes, path.endsWith(".gif"))
                }
            }.getOrNull()
            ui {
                if (shown != null) images.put(path, shown)
                done(shown)
            }
        }
    }

    private fun isVideo(path: String) = path.substringAfterLast('.').lowercase() in setOf("mp4", "m4v", "webm", "mov")

    private fun decodeImage(bytes: ByteArray, gif: Boolean): Any? {
        // API 28 (Android 9): a GIF is read frame by frame, so it plays instead of looking frozen.
        if (gif && android.os.Build.VERSION.SDK_INT >= 28) {
            val animated = runCatching {
                // API 28 (Android 9): `decodeDrawable` gives an animated GIF as a drawable that
                // plays its frames; a still file gives a plain Drawable, which we ignore.
                val source = android.graphics.ImageDecoder.createSource(bytes)
                android.graphics.ImageDecoder.decodeDrawable(source) as? android.graphics.drawable.AnimatedImageDrawable
            }.getOrNull()
            if (animated != null) return animated
        }
        val bounds = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
        android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / sample > 2048) sample *= 2
        val options = android.graphics.BitmapFactory.Options().apply { inSampleSize = sample }
        return android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    }

    fun detach(attachment: Attachment) {
        attachments.remove(attachment)
    }

    // Dictation: the phone records, the PC's own whisper writes it down - no third party.

    fun toggleRecording(context: Context) {
        if (recording) {
            val wav = recorder?.stop()
            recorder = null
            recording = false
            val (pc, _) = open ?: return
            if (wav == null || wav.size < 16000) {
                toast = app.getString(R.string.voice_too_short)
                return
            }
            transcribing = true
            app.io.execute {
                val result = runCatching { app.core.transcribe(pc, wav) }
                ui {
                    transcribing = false
                    result.onSuccess { heard -> draft = (draft.trimEnd() + " " + heard.trim()).trim() }
                        .onFailure { error = describe(it) }
                }
            }
            return
        }
        val started = runCatching { VoiceRecorder(context).also { it.start() } }
        started.onSuccess { recorder = it; recording = true }
            .onFailure { error = app.getString(R.string.voice_no_mic, it.message ?: "") }
    }

    // Reading an answer aloud, by the phone's own speech engine.

    fun speak(text: String) {
        if (speaking == text) {
            stopSpeaking()
            return
        }
        val say = {
            speaking = text
            val engine = tts
            engine?.language = Locale.getDefault()
            engine?.speak(Speech.plain(text), TextToSpeech.QUEUE_FLUSH, null, "po")
        }
        if (tts != null && ttsReady) {
            say()
            return
        }
        tts = TextToSpeech(app) { status ->
            ui {
                ttsReady = status == TextToSpeech.SUCCESS
                if (ttsReady) {
                    tts?.setOnUtteranceProgressListener(object : android.speech.tts.UtteranceProgressListener() {
                        override fun onStart(id: String?) {}
                        override fun onDone(id: String?) = ui { speaking = null }
                        @Deprecated("Deprecated in Java")
                        @Suppress("OVERRIDE_DEPRECATION")
                        override fun onError(id: String?) = ui { speaking = null }
                    })
                    say()
                } else {
                    error = app.getString(R.string.speak_unavailable)
                }
            }
        }
    }

    fun stopSpeaking() {
        tts?.stop()
        speaking = null
    }

    // What the core says on its own.

    override fun onSession(pc: String, key: String, update: SessionUpdate) = ui {
        if (open != pc to key) return@ui
        loading = false
        // Rows before `from` are unchanged: only the end is replaced.
        while (rows.size > update.from.toInt()) rows.removeAt(rows.size - 1)
        rows.addAll(update.items)
        status = update.status
        globalLoading = update.status.loading
        // A screen the session opened by itself on the PC (the setup at the first start): it
        // opens here too, once, unless something else is on screen.
        update.status.offer?.let { line ->
            if (menu == null && !menuLoading && approval == null && question == null && offered.add("$pc|$key|$line")) command(line)
        }
        running = update.busy
        approval = update.approval
        question = update.question
        closed = update.closed
        update.subagents?.let { subagents = it }
    }

    override fun onLink(pc: String, state: LinkState) = ui { links[pc] = state }

    override fun onAlert(pc: String, key: String, alert: Alert) = ui {
        if (inForeground && open == pc to key) return@ui
        val (title, text) = when (alert) {
            is Alert.Approval -> app.getString(R.string.alert_approval) to "${alert.tool} - ${alert.summary}"
            is Alert.Question -> app.getString(R.string.alert_question) to alert.question
            is Alert.TurnEnded -> (alert.title.ifBlank { app.getString(R.string.alert_turn_ended) }) to (alert.error ?: alert.last)
            is Alert.Heads -> alert.title to alert.text
        }
        val intent = Intent(app, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_NEW_TASK
            putExtra("pc", pc); putExtra("key", key)
        }
        val pending = android.app.PendingIntent.getActivity(app, key.hashCode(), intent, android.app.PendingIntent.FLAG_IMMUTABLE or android.app.PendingIntent.FLAG_UPDATE_CURRENT)
        val notification = NotificationCompat.Builder(app, PoApp.CHANNEL_ALERTS)
            .setSmallIcon(R.drawable.ic_po)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setAutoCancel(true)
            .setContentIntent(pending)
            .build()
        runCatching { app.getSystemService(NotificationManager::class.java)?.notify(key.hashCode(), notification) }
    }
}

/** A folder of Po Labs (its workspace, a trial's sandbox): `…\po\labs\…`. */
fun isLabsFolder(path: String): Boolean = path.replace('\\', '/').lowercase().contains("/po/labs/")

/** What a spoken answer says: the text without its markdown marks. */
object Speech {
    fun plain(text: String): String = text
        .replace(Regex("```[\\s\\S]*?```"), " ")
        .replace(Regex("\\[([^\\]]+)]\\([^)]+\\)"), "$1")
        .replace(Regex("[*_`#>]+"), "")
        .replace(Regex("\\s+"), " ")
        .trim()
}
