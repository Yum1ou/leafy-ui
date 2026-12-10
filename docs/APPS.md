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

## Status (LeafyUI in Rust, shell modules)

`leafy-apps` now exists with a minimal Files window (see below). Notes/games
are still absent and were not faked. The shell's own Glitter panels ARE
ported inside `leafy-shell`:

| Glitter QML | Rust module | Status |
| --- | --- | --- |
| Slide / WaveSlide + MusicProgress | `music::paint_wave`, `widgets::slider` | wave (animated amp, 28px pressed handle) + compact; drag-scrub seek |
| Tablet | `tablet` | pill, swipe/hold gestures, recents; spring fade/slide |
| PassShapes | `pass_shapes` | drawn by the lock panel: one shape per typed character (count only) |
| Lock | `lock` (leafy-shell) + IPC `lock` | modal panel; password verified through real PAM (`pam_authenticate`, service `leafy-lock` then `login`); never stored/compared in Rust. Requires a PAM service file installed by the system (`/etc/pam.d/leafy-lock` recommended), falling back to `login` |
| Files | `leafy-apps::files` + `leafy-files` bin + IPC `files` | real `read_dir` listing, Up/navigate, `xdg-open`; search filter (`query`), scrolling, Trash button/`Delete` moves to `~/.local/share/Trash/files` |
| Notes | `leafy-apps::notes` + `leafy-notes` bin + IPC `notes` | real `.txt` files under `$XDG_DATA_HOME/leafy-notes/`; list + editor, Save/Delete, autosave on close when dirty |
| Game (Memory) | `leafy-apps::game` + `leafy-game` bin + IPC `game` | 4x4 memory, pairs/moves/win state, restart reshuffle; deterministic tests |
| PowerMenu | `power` | Lock opens the PAM lock panel; Logout/Reboot/Shutdown real commands; dangerous actions need second tap (armed) |
| Decor compact | `decor` (`exp_since`) | expanded compact bar collapses after `compact` seconds (0/1/3/5) off the bar, like QML |
| Gamepad | compositor spawn in `App::new` | only if `glitter-pad.py` exists on disk |
| Decor / AltTab / CC / Search / Settings | `decor`, `alttab`, `cc`, `search`, `settings` | in shell |
