# LeafyUI architecture

## One process, four layers

```
            ┌──────────────────────────────────────────────┐
 input ───► │ leafy-compositor: Wayland, seat, outputs      │
            │   ├─ control socket (leafyctl)                │
            │   ├─ session (config, spawn, reload)          │
            │   └─ shell: LeafyUI::Shell                    │
            │        ├─ layout engine  (leafy-core)         │
            │        ├─ widgets       (leafy-shell)         │
            │        ├─ scene         (leafy-render)        │
            │        └─ modules       (leafy-core registry) │
            └──────────────────────────────────────────────┘
```

The shell is a **library**. It never owns a socket, a device or the event loop.
The compositor calls `tick`, `layout`, `draw` and forwards pointer events.
Consequences:

* no IPC between window manager and panel (the old Hyprland/Quickshell split);
* one allocator, one thread pool story, one profiler;
* the shell is fully unit-testable without a GPU or a Wayland display.

## Crate responsibilities

### `leafy-core` — no dependencies

| Module | Contents |
| --- | --- |
| `color` | sRGB ↔ Oklab/Oklch, gamut mapping, tonal palettes, M3 roles |
| `theme` | type scale, shape scale, density, elevation, motion tokens |
| `spring` | closed-form damped oscillator, 2-D pairs, settle time |
| `layout` | `BarSpec`, three zones, weights, overflow by priority, struts |
| `config` | INI-like parser, typed config, atomic save, unknown-key retention |
| `modules` | lazy registry: subscribe → instantiate, idle → drop, budget |
| `state` | workspace/window model, MRU focus, directional focus |
| `ipc` | request grammar shared by server and `leafyctl` |
| `json` | minimal parser/writer (reused from the Glitter tools) |

### `leafy-render` — no GPU dependency

* `shaders` — GLSL ES 3.00 sources compiled into the binary.
* `scene` — 40-byte vertices, command list, damage, `BlurPlan`.
* `atlas` — shelf-packed 8-bit glyph atlas with a hard size and whole-atlas
  reset on overflow.
* `text` — fontdue rasterisation, font load/unload, layout and measurement.

The GPU backend consumes this data; nothing here assumes OpenGL. A future
Vulkan or software backend reuses the same scene.

### `leafy-shell`

* `apps` — lazy `.desktop` index, ranking, terminal wrapping.
* `datetime` — civil calendar + `strftime` subset; local offset via libc.
* `fonts` — font discovery and face selection without fontconfig.
* `icons` — vector icons from SDF primitives (no icon theme, no SVG).
* `widgets` — width/draw for every built-in widget kind.
* `sources` — sysfs-backed modules (battery, network, audio stub).
* `shell` — bar/dock/launcher/notification/OSD orchestration, IPC handling.

### `leafy-compositor`

Smithay 0.7 with only `backend_winit`, `renderer_gl` and `wayland_frontend`.
Handlers: compositor, xdg-shell, shm, seat, data-device. The control socket is
drained once per frame; no extra threads.

`session.rs` is backend-agnostic and will be reused by the DRM backend:
config bootstrap, action execution, spawn policy.

## Memory model

Every cache has an explicit owner and bound:

| Cache | Bound | Unload trigger |
| --- | --- | --- |
| module instances | 16 MB registry budget | idle timeout / budget / `unload_all` |
| glyph atlas | fixed 1024² R8 | in-place reset + generation bump |
| glyph metrics | one entry per (face, char, px) | font unload |
| app index | `.desktop` entries | 60 s after launcher closes |
| scenes / vertex arrays | reused capacity | session end |
| blur chain | `BlurPlan` levels | surface hidden/opaque |

No global statics hold buffers. No `Rc` cycles. Modules are `Box<dyn Module>`
and their `Drop` is the unload path.

## Spring motion

`Spring::eval(start, v0, target, t)` solves

```
x'' + 2ζω x' + ω²(x - target) = 0
```

for under-, critically- and over-damped cases. `SpringState` stores only
`(position, velocity, start, start_velocity, target, elapsed)`, so retargeting
keeps momentum and a frame drop cannot blow up the animation. Tokens in
`spring::tokens` follow the Expressive motion bands; `settle_time` lets the
compositor schedule a wake-up instead of rendering idle frames.

## Glass and refraction

`Glass` is 14 floats per surface. The fragment shader:

1. evaluates a superellipse field and its gradient (analytic normal);
2. bends the backdrop UV by `normal * thickness * refraction` near the rim;
3. samples R, G, B at slightly different offsets for dispersion;
4. applies saturation → contrast → brightness → tint;
5. dithers against 8-bit banding;
6. outputs premultiplied alpha.

There is **no rim highlight, no border stroke and no specular edge** — the
requested look. Blur comes from a downsample/tent-upsample chain at half
resolution per level, and surfaces that are opaque or fully transparent skip
the chain.

## IPC and security

`$XDG_RUNTIME_DIR/leafyui.sock`, mode 0600, line-delimited JSON, 4 KB request
cap, 250 ms per-client timeout, no auth beyond filesystem permissions. The
protocol is deliberately small so it can be fuzzed easily.

## Testing

`cargo test --workspace` (178 tests at the time of writing) covers colour
contrast invariants, spring regimes and frame-rate independence, layout
overflow/weights/struts, config round-trips and unknown-key retention, module
lazy load/unload/budget, atlas bounds, shader uniform consistency, scene
batching, app search ranking, local time formatting, dock hit-testing, glass
clamping, and the control socket round-trip.
