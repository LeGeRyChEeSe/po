//! Contents of the settings panel (F2): each row is bound to the `/…` command that applies
//! it, so the panel, the palette and typed input all go through the same code (`commands.rs`).

use po_agent::Agent;
use po_core::Origin;
use po_router::BudgetMode;
use po_tui::settings::{Row, Tab};

use crate::commands::Extras;
use po_i18n::t;

fn options(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(label, command)| ((*label).to_owned(), (*command).to_owned())).collect()
}

/// Numbers to choose among, the one in force with them: one chosen outside the list is added at
/// its place, rather than another one shown instead.
fn numbers(values: &[u64], now: u64) -> (Vec<u64>, usize) {
    let mut all = values.to_vec();
    if !all.contains(&now) {
        all.push(now);
        all.sort_unstable();
    }
    let at = all.iter().position(|n| *n == now).unwrap_or(0);
    (all, at)
}

fn position(options: &[(String, String)], label: &str) -> usize {
    options.iter().position(|(l, _)| l == label).unwrap_or(0)
}

/// `engines`: the one-line summary of the engines (`/moteurs`), known to the caller.
pub fn tabs(agent: &Agent, extras: &Extras, engines: &str) -> Vec<Tab> {
    vec![session(agent), subagents(agent), models(agent, engines), tools(agent, extras)]
}

fn session(agent: &Agent) -> Tab {
    let s = &agent.settings;
    let labs_on = crate::labs::enabled();
    let (minutes, minutes_now) = numbers(&[0, 10, 30, 60, 120], po_tui::labs::idle_minutes());
    let featured = vec![
        Row::choice(
            po_i18n::t!("labs.name"),
            vec![
                (po_i18n::t!("labs.state_off").to_owned(), "/labs off".into()),
                (po_i18n::t!("labs.state_on").to_owned(), "/labs on".into()),
            ],
            usize::from(labs_on),
        )
        .hint(po_i18n::t!("labs.setting_hint"))
        .featured(),
        Row::choice(
            po_i18n::t!("labs.timer_label"),
            minutes
                .iter()
                .map(|m| {
                    let label = if *m == 0 { po_i18n::t!("labs.timer_never").to_owned() } else { format!("{m} min") };
                    (label, format!("/labs minuteur {m}"))
                })
                .collect(),
            minutes_now,
        )
        .hint(po_i18n::t!("labs.timer_hint")),
        Row::prompt(
            format!("{} · {}", po_i18n::t!("labs.shortcut_label"), po_tui::labs::shortcut("labs").label()),
            "/shortcut labs ",
        )
        .hint(po_i18n::t!("labs.shortcut_hint")),
        Row::prompt(
            format!("{} · {}", po_i18n::t!("labs.pause_label"), po_tui::labs::shortcut("pause").label()),
            "/shortcut pause ",
        )
        .hint(po_i18n::t!("labs.shortcut_hint")),
        Row::choice(
            po_i18n::t!("common.language.label"),
            vec![("Français".into(), "/language fr".into()), ("English".into(), "/language en".into())],
            usize::from(po_i18n::lang() == po_i18n::Lang::En),
        )
        .hint(po_i18n::t!("common.language.hint")),
    ];
    let server = crate::engines_ops::server_setting_label(agent, t!("cmd.panel.server"));
    let server = server.as_str();
    let effort = options(&[
        (server, "/effort default"),
        ("none", "/effort none"),
        ("low", "/effort low"),
        ("medium", "/effort medium"),
        ("high", "/effort high"),
    ]);
    let current = position(&effort, s.reasoning_effort.as_deref().unwrap_or(server));

    let mut thinking_budget = options(&[
        ("auto", "/effort budget auto"),
        ("2k", "/effort budget 2k"),
        ("4k", "/effort budget 4k"),
        ("8k", "/effort budget 8k"),
        ("16k", "/effort budget 16k"),
        (t!("cmd.panel.thinking_budget.server"), "/effort budget off"),
    ]);
    let current_budget = match s.thinking_budget {
        None => 0,
        Some(0) => thinking_budget.len() - 1,
        Some(n) => {
            let label = if n % 1024 == 0 { format!("{}k", n / 1024) } else { n.to_string() };
            thinking_budget.iter().position(|(l, _)| *l == label).unwrap_or_else(|| {
                thinking_budget.push((label, format!("/effort budget {n}")));
                thinking_budget.len() - 1
            })
        }
    };

    use po_tui::render::Verbosity;
    let verbosity: Vec<(String, String)> =
        Verbosity::ALL.iter().map(|v| (v.label().to_owned(), format!("/verbosity {}", v.as_str()))).collect();
    let current_verbosity = Verbosity::ALL.iter().position(|v| *v == Verbosity::current()).unwrap_or(1);

    let mut temperature = options(&[
        (server, "/temperature defaut"),
        ("0.2", "/temperature 0.2"),
        ("0.6", "/temperature 0.6"),
        ("1.0", "/temperature 1.0"),
    ]);
    let current_t = match s.temperature {
        None => 0,
        Some(t) => {
            let label = format!("{t:.1}");
            match temperature.iter().position(|(l, _)| *l == label) {
                Some(i) => i,
                None => {
                    temperature.push((format!("{t}"), format!("/temperature {t}")));
                    temperature.len() - 1
                }
            }
        }
    };

    let modes = [BudgetMode::MaxQuality, BudgetMode::Balanced, BudgetMode::SaveMaxTokens, BudgetMode::Offline];
    let names = ["max-quality", "balanced", "save-max-tokens", "offline"];
    let budget: Vec<(String, String)> =
        modes.iter().zip(names).map(|(m, n)| (m.label().to_owned(), format!("/mode {n}"))).collect();
    let current_mode = modes.iter().position(|m| *m == agent.router().mode()).unwrap_or(0);

    let modes = options(&[("auto", "/auto"), ("auto · bypass", "/auto-bypass"), ("plan", "/plan"), ("builder", "/builder"), ("bypass", "/bypass")]);
    let current_work = position(&modes, agent.work_mode().get().label());
    let mut rows = vec![
        Row::choice(t!("cmd.panel.work_mode"), modes, current_work).hint(t!("cmd.panel.work_mode.hint")),
        Row::choice(t!("cmd.panel.verbosity"), verbosity, current_verbosity).hint(t!("cmd.panel.verbosity.hint")),
        Row::choice(t!("cmd.panel.effort"), effort, current).hint(t!("cmd.panel.effort.hint")),
        Row::choice(t!("cmd.panel.thinking_budget"), thinking_budget, current_budget)
            .hint(t!("cmd.panel.thinking_budget.hint")),
        Row::choice(t!("cmd.panel.temperature"), temperature, current_t).hint(t!("cmd.panel.temperature.hint")),
        Row::choice(
            t!("cmd.panel.thinking"),
            options(&[(t!("cmd.panel.thinking.folded"), "/thinking off"), (t!("cmd.panel.thinking.streamed"), "/thinking on")]),
            usize::from(s.show_thinking),
        )
        .hint(t!("cmd.panel.thinking.hint")),
        Row::choice(t!("cmd.panel.budget"), budget, current_mode).hint(t!("cmd.panel.budget.hint")),
        Row::prompt(t!("cmd.panel.add_criterion"), "/criteria add ").hint(t!("cmd.panel.add_criterion.hint")),
    ];
    for (i, criterion) in s.criteria.iter().enumerate() {
        rows.push(
            Row::run(t!("cmd.panel.criterion", n = i + 1), criterion.clone(), format!("/criteria remove {}", i + 1))
                .hint(t!("cmd.panel.criterion.hint")),
        );
    }
    rows.push(Row::run(t!("cmd.panel.compact"), "", "/compact").hint(t!("cmd.panel.compact.hint")));
    rows.push(Row::run(t!("cmd.panel.new"), "", "/new").hint(t!("cmd.panel.new.hint")));
    rows.splice(0..0, featured);
    Tab { title: t!("cmd.panel.tab.session").into(), rows }
}

fn subagents(agent: &Agent) -> Tab {
    let mut rows = vec![Row::choice(
        t!("cmd.panel.delegation"),
        options(&[(t!("cmd.panel.enabled_f"), "/delegation on"), (t!("cmd.panel.disabled_f"), "/delegation off")]),
        usize::from(!agent.delegation_enabled()),
    )
    .hint(t!("cmd.panel.delegation.hint"))];

    if let Some(model) = agent.session_model() {
        let detected = agent.detected_slots(&model);
        let mut parallel = vec![(format!("auto ({detected})"), "/agents parallele auto".to_owned())];
        for n in 1..=4 {
            parallel.push((n.to_string(), format!("/agents parallele {n}")));
        }
        let current = agent.subagent_settings.max_parallel.map(|n| n.min(4)).unwrap_or(0);
        rows.push(
            Row::choice(t!("cmd.panel.parallelism"), parallel, current)
                .hint(t!("cmd.panel.parallelism.hint", model = model.display_name, detected = detected)),
        );
    }

    let mut choices = vec![("session".to_owned(), String::new()), ("auto".to_owned(), String::new())];
    choices.extend(agent.router().models().iter().map(|m| (m.id.clone(), String::new())));
    for profile in agent.profiles() {
        let options: Vec<(String, String)> = choices
            .iter()
            .map(|(id, _)| (id.clone(), format!("/agents modele {} {id}", profile.name)))
            .collect();
        let current = position(&options, &agent.model_choice(profile));
        rows.push(Row::choice(format!("{} · {}", profile.name, profile.tools.label()), options, current).hint(t!(
            "cmd.panel.agent.hint",
            description = profile.description,
            source = profile.source.label()
        )));
    }
    rows.push(Row::prompt(t!("cmd.panel.agent_new"), "/agents creer ").hint(t!("cmd.panel.agent_new.hint")));
    rows.push(Row::prompt(t!("cmd.panel.agent_global"), "/agents creer global ").hint(t!("cmd.panel.agent_global.hint")));
    rows.push(Row::run(t!("cmd.panel.reload"), "", "/agents recharger").hint(t!("cmd.panel.reload.hint")));
    Tab { title: t!("cmd.panel.tab.subagents").into(), rows }
}

fn models(agent: &Agent, engines: &str) -> Tab {
    let router = agent.router();
    let mut choice = vec![(t!("cmd.panel.automatic").to_owned(), "/model auto".to_owned())];
    choice.extend(router.models().iter().map(|m| (m.id.clone(), format!("/model {}", m.id))));
    let current = router.pinned().map(|id| position(&choice, id)).unwrap_or(0);
    let mut rows = vec![Row::choice(t!("cmd.panel.session_model"), choice, current).hint(t!("cmd.panel.session_model.hint"))];
    for model in router.models() {
        let origin = match &model.origin {
            Origin::Local { .. } => t!("cmd.panel.local"),
            _ => t!("cmd.panel.cloud"),
        };
        let state = if router.is_disabled(&model.id) { t!("cmd.panel.excluded") } else { "" };
        rows.push(Row::info(
            format!("  {}", model.id),
            format!("{origin} · {} k tokens{state}", model.context_window / 1024),
        ));
    }
    // The engines first: for a beginner, the way in to everything local.
        rows.push(Row::open(t!("cmd.panel.engines"), engines, "/engines").hint(t!("cmd.panel.engines.hint")));
    rows.push(Row::run(t!("cmd.panel.server_row"), t!("cmd.panel.server_row.value"), "/server").hint(t!("cmd.panel.server_row.hint")));
    rows.push(Row::run(t!("cmd.panel.gguf"), "", "/local").hint(t!("cmd.panel.gguf.hint")));
    // The conversations parked on disk: their limits.
    let pref = |key: &str, default: u64| {
        po_i18n::prefs::get_str(key).and_then(|v| v.trim().parse::<u64>().ok()).filter(|n| *n > 0).unwrap_or(default)
    };
    let (quotas, quota) = numbers(&[5, 10, 20, 50, 100], pref("kv_quota_gb", po_local::kvstore::DEFAULT_QUOTA_GB));
    rows.push(
        Row::choice(
            t!("cmd.panel.kv_quota"),
            quotas.iter().map(|g| (format!("{g} Go"), format!("/cache limite {g}"))).collect(),
            quota,
        )
        .hint(t!("cmd.panel.kv_quota.hint")),
    );
    let (ages, age) = numbers(&[1, 3, 7, 30], pref("kv_max_days", po_local::kvstore::DEFAULT_MAX_DAYS));
    rows.push(
        Row::choice(
            t!("cmd.panel.kv_days"),
            ages.iter().map(|d| (t!("cmd.panel.kv_days.value", n = d), format!("/cache jours {d}"))).collect(),
            age,
        )
        .hint(t!("cmd.panel.kv_days.hint")),
    );
    rows.push(Row::run(t!("cmd.panel.kv_clear"), "", "/cache vider").hint(t!("cmd.panel.kv_clear.hint")));
    Tab { title: t!("cmd.panel.tab.models").into(), rows }
}

fn tools(agent: &Agent, extras: &Extras) -> Tab {
    let mut rows = Vec::new();
    for entry in &extras.mcp {
        rows.push(
            Row::run(format!("MCP {}", entry.config.name), t!("cmd.panel.mcp_on", n = entry.tools), format!("/mcp retirer {}", entry.config.name))
                .hint(t!("cmd.panel.mcp_on.hint")),
        );
    }
    for config in &extras.mcp_available {
        rows.push(
            Row::run(format!("MCP {}", config.name), t!("cmd.panel.mcp_off"), format!("/mcp activer {}", config.name))
                .hint(t!("cmd.panel.mcp_off.hint")),
        );
    }
    rows.push(Row::prompt(t!("cmd.panel.mcp_add"), "/mcp ajouter ").hint(t!("cmd.panel.mcp_add.hint")));
    rows.push(Row::run(t!("cmd.panel.skills"), format!("{}", extras.skills.len()), "/skills").hint(t!("cmd.panel.skills.hint")));
    rows.push(Row::info(t!("cmd.panel.instructions"), t!("cmd.panel.instructions.value", n = extras.instructions.len())));
    rows.push(Row::run(t!("cmd.panel.visible_tools"), format!("{}", agent.registry().names().len()), "/tools"));
    let voice = po_tui::voice::Settings::load();
    rows.push(
        Row::choice(
            t!("cmd.panel.voice"),
            vec![(t!("cmd.panel.disabled_f").into(), "/voice off".into()), (t!("cmd.panel.enabled_f").into(), "/voice on".into())],
            usize::from(voice.enabled),
        )
        .hint(t!("cmd.panel.voice.hint")),
    );
    rows.push(
        Row::choice(
            t!("cmd.panel.voice_engine"),
            vec![(t!("cmd.voice.cpu").into(), "/voice engine cpu".into()), (t!("cmd.panel.gpu").into(), "/voice engine gpu".into())],
            usize::from(voice.gpu.is_some()),
        )
        .hint(t!("cmd.panel.voice_engine.hint")),
    );
    let models = ["small", "base", "turbo"];
    rows.push(
        Row::choice(
            t!("cmd.panel.voice_model"),
            models.iter().map(|m| (m.to_string(), format!("/voice model {m}"))).collect(),
            models.iter().position(|m| *m == voice.model).unwrap_or(0),
        )
        .hint(t!("cmd.panel.voice_model.hint")),
    );
    rows.push(
        Row::run(
            t!("cmd.panel.voice_install"),
            voice.missing().map(|_| t!("cmd.panel.todo")).unwrap_or(t!("cmd.panel.ready")),
            "/voice install",
        )
        .hint(t!("cmd.panel.voice_install.hint")),
    );
    Tab { title: t!("cmd.panel.tab.tools").into(), rows }
}
