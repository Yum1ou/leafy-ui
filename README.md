# LeafyUI

A lightweight, spring-animated desktop environment for Linux, written from
scratch in Rust. Material 3 Expressive, refractive glass instead of glass
borders, a panel layout engine more flexible than KDE's, and a memory budget
that does not creep.

This is the successor to the Quickshell/Hyprland project previously called
*Glitter*. Nothing in `../glitter/` is modified; LeafyUI starts on a clean
architecture.

## Status

| Area | State |
| --- | --- |
| Colour engine (OKLCH → Material 3 roles) | working, tested |
| Spring motion system | working, tested (analytic, frame-rate independent) |
| Glass/refraction model + GLSL | working, tested there are no border rims |
| Panel layout engine (3 zones, weights, priorities, per-monitor) | working, tested |
| Config format, round-trip, forward-compatible unknown keys | working, tested |
| Lazy module registry with idle unload + memory budget | working, tested |
| Glyph atlas, text, scene batching | working, tested |
| Shell widgets, bar, dock, launcher, notifications, OSD | working (model + scene) |
| Music text + audio visualiser (4 styles) | working |
| Floating / tiling (dwindle) / scrolling window modes | working, tested |
| Settings app (appearance, bars, animations, output) | working — `leafyctl settings` |
| Layout presets + KDE-style add/remove/move widgets | working (`leafyctl`) |
| Window open/close/minimize springs: macOS / Android / hybrid | working (model + compositor alpha/travel) |
| Optional spring motion-blur trails | working (launcher + windows) |
| Wallpaper shader effects (aurora, mesh, ripple) | shader + config + winit GL hook wired |
| Output settings: rotation, scale, adaptive sync, mirror | model + config + accelerometer reader |
| Continuous corner radius + squircle smoothing | working |
| Autohide: edge reveal, timeout, dodge-windows | working |
| Offscreen preview renderer + PNG writer | working (`leafyui --preview`) |
| Wayland compositor | **nested (winit) development backend only** |
| DRM/udev session backend | next milestone, see `docs/ROADMAP.md` |
| Ported applications (`leafy-apps`) | planned, see `docs/APPS.md` |
| XWayland, portals, MPRIS | not yet |

Auto-rotation reads the kernel IIO angle channel directly, so it does not need
iio-sensor-proxy or D-Bus; the DRM backend is the one that applies the rotation
to the panel (the winit backend cannot rotate the host window).

In nested mode the bar is drawn as flat solid layers because the winit backend
exposes no custom-shader hook. `leafyui --preview=out.png` renders the complete
scene (glass, text, launcher, notifications, OSD, arranged windows) with the
software painter and writes a PNG, so the design can be reviewed without a GPU
or a display:

## Install

```sh
sh install.sh          # build + install to /usr/local
sh install.sh --user   # ~/.local, no root
```

The installer detects Arch/Artix/CachyOS, Debian/Ubuntu, Fedora, openSUSE,
Void, Alpine and Gentoo, installs only the build dependencies that build this
tree, compiles with the checked-in lockfile, and installs `leafyui` and
`leafyctl`. Local compilation means glibc, musl, systemd, openrc, runit, s6 and
dinit all work identically: there is no system service and no init-specific
configuration.

Run it from an existing graphical session:

```sh
leafyui
```

`leafyctl` controls the running instance:

```sh
leafyui --preview=preview.png       # one full frame, no display needed
leafyctl glass                      # all glass parameters
leafyctl glass refraction 0.6       # stronger bend at the edges
leafyctl glass dispersion 0.14      # more colour fringing
leafyctl glass thickness 20         # thicker slab
leafyctl glass blur_radius 32
leafyctl theme seed "#7c9cff"
leafyctl theme mode light
leafyctl bar main edge left
leafyctl bar dock autohide on
leafyctl bar dock autohide_overlap on     # hide while a window touches it
leafyctl bar dock autohide_timeout_ms 1200 # or hide after leaving it
leafyctl bar main add end visualizer@viz
leafyctl bar main remove clock
leafyctl bar main move clock center       # or: align clock center
leafyctl layout preset gnome               # leafy | gnome | taskbar | minimal
leafyctl layout get                        # window mode + every bar/widget
leafyctl wm mode tiling                    # floating | tiling | scrolling
leafyctl settings                   # open the settings panel
leafyctl launcher
leafyctl stats
```

## Configuration

One file: `~/.config/leafyui/leafy.conf`. It is created on first start and is
fully commented by structure:

```ini
[theme]
seed = "#7c9cff"
dynamic = true          # follow the wallpaper
mode = dark             # light | dark | auto
variant = expressive    # expressive | standard
animations = true
radius = 18             # continuous, 0 = sharp, 32 = very round
smoothing = 0.55        # 0 = rounded rect, 1 = Apple-like squircle
ui_scale = 1

[glass]
blur_radius = 24
blur_passes = 2
refraction = 0.35
dispersion = 0.06
thickness = 12
opacity = 0.62
squircle = 2.4

[output]
rotation = normal       # normal | 90 | 180 | 270
auto_rotate = false     # read in_angl1_* from /sys/bus/iio (Surface Pro 7)
hysteresis_deg = 12     # dead band at 45° to stop flicker
scale = 1
adaptive_sync = true
mirror = none

[animations]
window_style = hybrid   # macos | android | hybrid
motion_blur = 0.3       # 0 = off; ghosts follow spring velocity

[wallpaper]
effect = aurora         # solid | aurora | mesh | ripple
tint = "#7c9cff"
speed = 0.35
intensity = 0.55
scale = 1.4
pointer_ripples = true

[wm]
mode = floating         # floating | tiling | scrolling

[bar.main]
edge = top              # top | bottom | left | right
depth = 40
floating = true
autohide = false
autohide_overlap = false # dodge windows (KDE)
autohide_timeout_ms = 0  # 0 = edge reveal only
start = launcher, workspaces
center = clock
end = visualizer, music, tray, battery, power

[bar.main.widget.visualizer]
style = bars            # bars | wave | dots | blocks

[bar.main.widget.clock]
format = "%H:%M"
date = "%a, %d %b"
```

Unknown keys survive a rewrite, so a config written by a newer LeafyUI is not
destroyed by an older build.

### Panel layout, beyond KDE

A bar is three independent zones (`start`, `center`, `end`). Each widget has:

* `kind` and a stable `id` (`media@player1`),
* `size`: `intrinsic`, a pixel value, or `weight` / `weight:2`,
* `priority` (higher survives a narrow screen),
* free-form properties (`format`, `date`, `path`, …).

Bars can be `full`, `fit` or a fixed length, aligned start/center/end, floating
or edge-attached, on any edge, per monitor (`monitor = DP-1`), with three
autohide behaviours and a separate `[bar.dock]`/`[bar.taskbar]`. Overflow drops
the lowest-priority widgets first and never clips a widget in half. The same bar
can be a top bar on one output and a left bar on another.

Widgets can be added, removed and moved between zones at runtime
(`leafyctl bar <id> add|remove|move`), and four presets replace the whole layout
in one command. That is the single editing surface; there is no second options
panel to keep in sync.

## Why it stays light

* **No per-frame allocation** in the hot path: scenes, vertex buffers and text
  quads are reused; layout runs only on config/monitor changes.
* **Analytic springs** instead of curve tables: two floats of state per
  animation, O(1) per frame, identical at 30 and 240 Hz.
* **Lazy modules**: a module is created on first subscription and dropped after
  its idle timeout; a 16 MB budget evicts idle modules. No threads, no watchers,
  no open files when unused.
* **Bounded glyph atlas**: 1 MB, cleared as a whole when full; no unbounded
  per-size caches.
* **Lazy app index**: scanned when the launcher opens, released a minute after
  it closes.
* **Blur only where needed**: opaque or fully transparent surfaces skip the
  backdrop chain entirely; `BlurPlan` halves resolution per pass.
* **No Electron, no Qt, no QML**: one process for compositor and shell.

## Workspace

```
crates/leafy-core         colour, springs, config, layout, modules, wm, IPC (no deps)
crates/leafy-render       shaders, scene/vertex format, blur plan, glyph atlas, text
crates/leafy-shell        widgets, bar/dock/launcher/notifications, app index
crates/leafy-compositor   Wayland compositor + control socket (smithay)
crates/leafyctl           CLI client
```

Only two third-party dependencies exist outside Smithay: `fontdue` (TrueType
rasterising) and `libc` (local time). The renderer's shaders are compiled into
the binary.

## Documentation

* [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — how the pieces fit.
* [`docs/ROADMAP.md`](docs/ROADMAP.md) — DRM backend, session, protocols.
* [`docs/MIGRATION.md`](docs/MIGRATION.md) — what was reused from Glitter.
* [`docs/APPS.md`](docs/APPS.md) — porting the Glitter applications, shared crates.

## License

MIT. See `LICENSE` in the repository root (inherited from the project).
