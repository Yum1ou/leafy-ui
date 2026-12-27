# Roadmap

The v0.1 tree is the foundation: colour, motion, layout, glass, modules, shell
model and a runnable nested compositor. The order below is deliberate — each
step removes a limitation of the previous one without rewriting the shell.

## M2 — real session (next)

1. **DRM/KMS + udev backend** using Smithay's `backend_drm`, `backend_gbm`,
   `backend_egl`, `backend_session_libseat`, `backend_libinput`.
   - pick the primary GPU, handle hotplug, expose `wl_output` per connector;
   - cursor plane, hardware cursor when the format allows;
   - VT switch: drop GPU resources and `Registry::unload_all`, rebuild on return.
2. **Render the LeafyUI scene with the real shaders.**
   - one GL program per pipeline (glass, squircle, text, shadow);
   - backdrop chain from `BlurPlan`, cached FBOs per panel;
   - `GlesRenderer` custom element that uploads `Scene` vertices and uniforms.
3. **Damage-driven frame loop.** No redraw unless a spring is moving, a module
   marked dirty, a client committed, or the pointer requires it. This is where
   idle CPU goes to zero.
4. **Session integration**: `leafyui.desktop` in `/usr/share/wayland-sessions`,
   seatd/openrc/runit hints in the installer, no system service.
5. **Keyboard**: xkb keymap, modifiers, `Super+D` launcher, workspace binds from
   `[keys]`, repeat handling.

## M3 — desktop protocols

* `wlr-layer-shell` (external panels, notification daemons, wallpapers).
* fractional scaling and per-output transform/rotation; mixed-DPI layout.
* `xdg-activation`, `foreign-toplevel-management` for docks.
* idle inhibit, screen lock protocol, session lock surface.
* clipboard: `wlr-data-control` + primary selection persistence.
* screencopy / screenshot portal.
* `xdg-decoration`, server-side decorations for clients that need them.

## M4 — the services users notice

* notifications (server + history), MPRIS media widget with real progress,
  UPower battery, PipeWire volume via a small helper process,
  NetworkManager state through the existing module interface.
* portals: file chooser, settings, screenshot.
* wallpaper handling and dynamic colour from the actual wallpaper, not a seed.
* power menu, lock screen, session restore.
* XWayland — **not implemented yet** (the cargo feature is only a placeholder):
  X11-only applications do not run until an Xwayland server and an X11 window
  manager are added.

## M5 — window management

* ~~tiling layouts (dwindle/master) and scrolling columns~~ (core `Wm::arrange`
  and window modes are done; the compositor now sends every client its size and
  state each tick, see `crates/leafy-compositor/src/clients.rs`);
* overview with live window thumbnails (uses the same backdrop chain);
* tablet mode: Android-style recents (MIUI/iOS/Android presentations), split
  screen at 1/2, 1/3 and peek widths with drag-to-resize, and a floating bubble
  tray. Model and gestures only — no WebView, no Android runtime;
* touchpad gestures through `libinput`;
* rules (app-id → workspace/float/size) in config.

## M6 — distribution

* static musl builds and a signed release channel;
* reproducible package recipes for Arch, Void, Alpine, Debian;
* a minimal image based on Void/musl/runit: LeafyUI + seatd + a terminal.
  The absence of systemd/D-Bus dependencies in v0.1 is intentional preparation
  for that target.

## Non-goals

* Electron/Qt/QML in the shell process.
* Liquid-glass borders and specular rims (explicitly rejected).
* A plugin ABI that requires a scripting runtime; widgets are compiled in and
  data comes from modules.
