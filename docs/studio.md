# The Studio

The Studio makes images, videos and sounds on your PC with [ComfyUI](https://www.comfy.org/), from a
session, the command line or the phone app. It uses the ComfyUI you have, or one Po installs in its
own folder when you ask for it.

```bash
po studio setup [workflows folder]   # find or choose ComfyUI and its workflows
po studio fetch <workflow>           # download the models a workflow lacks
```

In a session:

| Command | Effect |
|---|---|
| `/studio` | where the Studio stands, the gallery, the workflows |
| `/studio make [workflow=<name>] [image=<path>] <description>` | start a generation |
| `/studio sound <n> [what is heard]` | add sound to a video of the gallery |
| `/studio fetch [workflow]` | download the models a workflow lacks |
| `/studio import <file.json>` | add a ComfyUI workflow |
| `/studio remove <file name>` | delete a generated file |

Good to know:

- The model can start a generation itself with its `generate` tool. It always asks first.
- Any ComfyUI workflow can be imported: Po converts it for ComfyUI's API.
- A generation needs the graphics card, so the local model is paused meanwhile and comes back after.
  Sessions wait for it.
- The phone follows a generation as it goes: the step, the sampler's progress, the result.
