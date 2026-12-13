# Local models

How Po finds, installs, starts, tunes and shares the models that run on your machine. Everything
here is also in the phone app, under **PC**.

## Engines

Po uses the engines it finds: llama.cpp, Strata, Ollama, LM Studio, vLLM, Unsloth Studio. It can
also install llama.cpp and Strata itself. Nothing is installed without your asking, and an engine
Po installs lives in Po's own folder: one you already have is left as it is.

```bash
po engines install            # llama.cpp, the version checked with this Po
po engines install newest     # its newest build
po engines versions           # every llama.cpp of this PC, yours and Po's
po engines pick <n>           # use that one, nothing else changes
po engines back               # the version used before
po engines strata install     # Strata, in Po's folder
po engines auto off           # stop following the versions Po recommends
```

In a session, `/engines` shows the same engines and `/setup` walks through the choice of an engine
and of a default model.

## Getting and starting a model

- `po models download` downloads the model recommended for this PC, or the one you name, each file
  checked against its published SHA-256. The phone app also searches Hugging Face.
- `po load <model>` loads a model for the next session, `po unload` frees the memory.
- `/model <name>` chooses the session's model, and starts it if it is not running.
- A model that would spill out of the graphics cards into the PC's memory is not started before you
  say so.

### One engine, several sessions

- **A model already loaded is used as it is.** Choosing it, or a pack it belongs to, never stops
  or reloads it.
- **A model started elsewhere is followed.** When you start a model or a pack from the phone or with
  `po load`, the open sessions say that it is loading. Those whose own model is no longer loaded
  take it once it is ready; a session whose model still runs keeps it. A message sent meanwhile
  waits for the new model.
- When another open session is using the engine, Po asks: answer with the loaded model, wait, or
  load your own.

## Finding the best settings

`po optimize <model>` loads a model several ways on your PC, measures each one and proposes the
fastest whose answers stay right. Nothing changes until you keep a setting.

```bash
po optimize <model or pack> [64k] [full] [vision]
po optimize show <model>      # what was measured
po optimize apply <model>     # keep the best setting
po optimize check <model>     # after an engine update
po optimize back <model>
```

It takes the graphics cards for a while. `po bench run` only measures the loaded model: writing,
reading and long context.

## Model packs

A pack groups models that work together: a default one, and one per role (planning, building,
reviewing, testing, exploring…) if you want.

```text
/pack new Duo big-model small-model
/pack role duo review small-model
/pack use duo
/pack auto duo on
```

- `po load pack:<id>` starts a pack like a model: its default model loads, and new sessions use the
  pack.
- When a role's model is not loaded, Po starts it beside the others if the cards have room, in their
  place otherwise. It says so before.
- **Auto mode** gives each role to the pack's model that does best in it, once Po has seen enough of
  its work. It does not unload the model set for your turn to load a better scored one.
- `/scores` shows how reliable each model is per kind of task, as measured on your own work.
- `/replay` has other models of the PC redo a subagent's task, then lets you keep the best result.

## Lending the graphics card to another program

`po hold "<reason>"` stops the local engine while a script needs the card, a video generation for
instance. Open sessions wait instead of failing, and none starts the engine again. `po release`
brings the model back.
