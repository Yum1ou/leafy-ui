# Applications — porting plan

The Quickshell tree in `../glitter/yumi/quickshell/desktop` contains roughly a
hundred QML files: launcher, dock, notification centre, control centre, lockscreen,
wallpaper picker, several games and small utilities. Porting all of them is a
larger project than the shell itself. This document fixes the architecture so
each port reuses the same code instead of growing its own fork.

## One crate, many binaries

```
crates/leafy-apps/
  src/lib.rs        shared window/app model, input routing, settings store
  src/kit/          buttons, sliders, toggles, lists, dialogs (drawn with leafy-render)
  src/games/        shared board/score/timer primitives
  src/bin/leafy-files.rs, leafy-notes.rs, leafy-settings.rs, ...
```

Every app links `leafy-core` + `leafy-render` (plus `leafy-shell` only when it
needs the bar), never QML, GTK or Qt. A window is the same `Scene` + input model
as the shell, so glass, springs, the glyph atlas and the SDF icon set are shared
by construction. There is no second theme engine and no per-app icon theme.

## What is reused, not rewritten

| Need | Existing shared code |
| --- | --- |
| Window chrome, resize, focus | `leafy_core::state::Wm` (+ `WindowMode`) |
| Rounded/squircle panels, glass | `leafy_render::Scene`, `Glass` |
| Text and fonts | `leafy_render::TextEngine`, `leafy_shell::fonts` |
| Icons | `leafy_shell::icons` (vector SDF, no icon theme) |
| Animations | analytic springs in `leafy_core::spring` |
| Config and persistence | `leafy_core::config` (INI-like, unknown-key preserving) |
| Timers, date, formatting | `leafy_core::time` |
| IPC | `leafy_core::ipc` grammar + `leafyctl` |

## Order

1. `leafy-settings` — reads/writes the same `leafy.conf`; this makes the shell
   configurable without a separate options stack.
2. `leafy-files` and `leafy-notes` — first real `leafy-apps` windows; they
   validate the shared kit (lists, text input, dialogs).
3. Games — ported on top of `games` primitives (board grid, score, timer) so a
   new game is mostly rules, not rendering.
4. The remaining Glitter utilities, replacing QML one file at a time.

## Not done yet

No application has been ported so far. `leafy-apps` does not exist as a crate
yet; this file is the agreed target, so the ports do not each invent their own
widgets, colours or animation curves. Until then `leafy-shell` is the only
consumer of the scene API.
