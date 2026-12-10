# Migrating from Glitter (Hyprland + Quickshell)

The old tree in `../glitter/` stays untouched. This document records what was
carried over, what was rewritten, and where old behaviour now lives.

## Reused directly

| Glitter | LeafyUI | Notes |
| --- | --- | --- |
| `rust/src/json.rs` | `leafy-core::json` | Same parser, plus a writer and tests. Had to be reused: it is small, allocation-light and already proven. |
| Design tokens from `Theme.qml` | `leafy-core::theme` | Type scale, radii, 38–54 px bar heights, floating gap, icon shapes became tokens. |
| Colour/palette ideas (`tools/make_palettes*.py`) | `leafy-core::color` | Replaced by generation from a seed instead of shipped palette tables. |
| Bar/dock semantics (`barPos`, `dockPos`, `taskbar`, `dockAutoHide`, `dockAlign`, `startPos`, `barBackdrop`) | `BarSpec` | Now per-monitor and per-zone, with weights and priorities. |
| Blur settings (`blurSize`, `blurPasses`, `glassAlpha`, tint) | `Glass` | Refraction, dispersion and thickness are new. |
| Spring animation option (`dockAnim: "spring"`) | `leafy-core::spring` | Becomes the only animation system, not an option. |
| App search/launch behaviour | `leafy-shell::apps` | `.desktop` scan kept lazy; terminal wrapping preserved. |
| Screenshot/volume/etc. scripts in `hypr/` | pending | Move into modules/actions as the protocol backends land. |

## Rewritten, because the old version could not meet the goals

| Old | Why it was replaced | New |
| --- | --- | --- |
| Hyprland as WM | separate process, Lua config, compositor not ours | compositor built on Smithay, same process as the shell |
| Quickshell/QML | Qt runtime, JS, per-widget object graphs | compiled Rust widgets and an immediate scene |
| `qs ipc call` | Quickshell-only bus | line protocol on a 0600 unix socket |
| `Timer`-driven animations | frame-rate dependent, allocations per tick | analytic springs |
| Always-loaded services | RSS creep, idle wake-ups | lazy module registry with idle unload |
| Per-palette tables | 16+ palettes shipped and synced | one colour engine, seed-generated |
| Icon packs + PNGs | hundreds of MB, recolouring scripts | vector icons from SDF primitives |
| Wallpaper effects/shader scripts | external Python, GPU cost | deferred to M4, behind the same scene |

## Old features not yet ported

Tracked so nothing is silently lost:

* wallpaper effects (`wallEffect`, `wallPulse`) and live wallpapers;
* music visualiser and lyrics;
* icon packs and themed-icon remapping;
* tablet mode / gamepad menus / mouse-keys;
* polkit agent UI and the file-manager drive panel;
* multi-language UI strings (`TrEn.js`);
* per-app settings pages (`glitter-settings`).

Each is a candidate for a module or an action, not a reason to add a runtime
dependency. The rule stays: data lives in the module registry, drawing stays in
the shell, and anything external is an action owned by the compositor.

## Config migration

The old `state.json` keys map onto `leafy.conf` sections:

| `state.json` | `leafy.conf` |
| --- | --- |
| `glassAlpha` | `[glass] opacity` |
| `blurSize` / `blurPasses` | `[glass] blur_radius` / `blur_passes` |
| `barPos` | `[bar.main] edge` |
| `dockPos`, `dockAlign`, `dockAutoHide`, `dockWide` | `[bar.dock] edge/align/autohide/length` |
| `taskbar` | `[bar.main] role = taskbar` |
| `sharp` | `[glass] squircle = 2` and `[bar.main] radius = 0` |
| `animations` | `[theme] animations` |
| `clock24` | `[bar.main.widget.clock] format = "%H:%M"` |

There is no automatic converter: the old state mixes themes, icon packs and
QML-only features, and a half-correct migration would be worse than a clean
default.
