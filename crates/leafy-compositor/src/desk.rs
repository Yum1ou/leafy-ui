//! The desktop's icons as a picture between the wallpaper and the windows
//! (`leafy_shell::desk` paints it), and files dragged from the desktop or a
//! Files window into any other window.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::input::pointer::GrabStartData;
use smithay::input::Seat;
use smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction;
use smithay::utils::{Rectangle, Size, Transform, SERIAL_COUNTER};
use smithay::wayland::selection::data_device::{start_dnd, ServerDndGrabHandler, SourceMetadata};

use leafy_render::{Rect, Scene};
use leafy_shell::Shell;

use crate::App;

/// A picture for every icon: picking one paints that one, not the screen.
#[derive(Default)]
pub(crate) struct DeskLayer {
    look: u64,
    pics: HashMap<String, (u64, MemoryRenderBuffer, (i32, i32))>,
    key: u64,
}

impl DeskLayer {
    /// The icons for an output showing `screen` of the desktop.
    pub fn elements(&mut self, renderer: &mut GlesRenderer, shell: &mut Shell, screen: Rect, scale: f32) -> Vec<MemoryRenderBufferRenderElement<GlesRenderer>> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        if shell.desk.items.is_empty() && shell.desk_widgets() == 0 {
            *self = Self::default();
            return Vec::new();
        }
        let look = {
            let mut h = DefaultHasher::new();
            let roles = &shell.theme.roles;
            (shell.icons_rev, shell.config.theme.icon_weight as u8, shell.config.theme.icon_style as u8, shell.theme.sharp, shell.theme.window_backdrops, &shell.config.theme.widget_bg, leafy_shell::shell::icon_key()).hash(&mut h);
            format!("{:?}", shell.theme.fx).hash(&mut h);
            for c in [roles.primary, roles.container_high, roles.surface, roles.on_surface, roles.container_low] {
                (c.r, c.g, c.b).hash(&mut h);
            }
            (scale.to_bits(), shell.theme.density.scale.to_bits(), shell.config.glass.squircle.to_bits()).hash(&mut h);
            h.finish()
        };
        if look != self.look {
            self.look = look;
            self.pics.clear();
        }
        let mut all = DefaultHasher::new();
        look.hash(&mut all);
        let mut out = Vec::new();
        let (items, widgets) = (&shell.desk.items, shell.desk_widgets());
        // A file's name has no slash.
        self.pics.retain(|n, _| items.iter().any(|i| i.name == *n) || n.strip_prefix("widget/").and_then(|i| i.parse::<usize>().ok()).is_some_and(|i| i < widgets));
        let icons = items.len();
        for i in 0..icons + widgets {
            let widget = i.checked_sub(icons);
            let (cell, sig) = widget.map_or_else(|| shell.desk.picture(i), |w| shell.desk_widget(w));
            if cell.x >= screen.right() || cell.right() <= screen.x || cell.y >= screen.bottom() || cell.bottom() <= screen.y {
                continue;
            }
            (cell.x.to_bits(), cell.y.to_bits(), sig).hash(&mut all);
            let name = widget.map_or_else(|| shell.desk.items[i].name.clone(), |w| format!("widget/{w}"));
            if self.pics.get(&name).is_none_or(|p| p.0 != sig) {
                let (w, h) = ((cell.w * scale).round().max(1.0), (cell.h * scale).round().max(1.0));
                let mut scene = Scene::new();
                scene.clear(w, h);
                scene.squircle = shell.config.glass.squircle;
                match widget {
                    Some(w) => shell.paint_desk_widget(w, scale, &mut scene),
                    None => {
                        let Shell { desk, theme, config, icon_cache, text, .. } = shell;
                        desk.paint(i, scale, theme, config.theme.icon_weight, icon_cache, text, &mut scene);
                    }
                }
                let mut canvas = leafy_render::software::Canvas::new(w as u32, h as u32);
                canvas.fill(leafy_core::Color::TRANSPARENT);
                canvas.paint(&scene, shell.text.atlas());
                let size = (w as i32, h as i32);
                let buffer = MemoryRenderBuffer::from_slice(&canvas.premultiplied(), Fourcc::Abgr8888, size, 1, Transform::Normal, None);
                self.pics.insert(name.clone(), (sig, buffer, size));
            }
            let Some((_, buffer, size)) = self.pics.get(&name) else { continue };
            let place = (((cell.x - screen.x) * scale).round() as f64, ((cell.y - screen.y) * scale).round() as f64);
            let src = Rectangle::from_size((size.0 as f64, size.1 as f64).into());
            out.extend(MemoryRenderBufferRenderElement::from_buffer(renderer, place, buffer, None, Some(src), Some(Size::from(*size)), Kind::Unspecified).ok());
        }
        self.key = all.finish();
        out
    }

    /// Changes with anything `elements` shows.
    pub fn key(&self) -> u64 {
        self.key
    }
}

/// `file://` addresses, one a line, as every toolkit reads them.
fn uri_list(files: &[PathBuf]) -> String {
    use std::os::unix::ffi::OsStrExt;
    let uri = |p: &Path| {
        let mut out = String::from("file://");
        for b in p.as_os_str().as_bytes() {
            match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
                b => out += &format!("%{b:02X}"),
            }
        }
        out + "\r\n"
    };
    files.iter().map(|p| uri(p)).collect()
}

impl App {
    /// Carry `files` with the pointer until its button is let go.
    pub(crate) fn drag_files(&mut self, files: Vec<PathBuf>) {
        let files: Vec<PathBuf> = files.into_iter().filter(|p| p.is_absolute() && p.exists()).collect();
        let Some(pointer) = self.seat.get_pointer().filter(|_| !files.is_empty() && self.dragged.is_empty()) else { return };
        // A finger in a window that hands its files over: it is ours now.
        if let Some(t) = self.client_touch.take() {
            if let Some(touch) = self.seat.get_touch() {
                touch.cancel(self);
            }
            self.touch_shell = Some(t);
        }
        // Asked for by a window: only the one that is being pressed may.
        if !self.press_consumed && self.touch_shell.is_none() && !pointer.is_grabbed() {
            return;
        }
        self.shell.drag_label = Some(match files.as_slice() {
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            many => leafy_core::i18n::counted(many.len(), ["item", "items"], ["element", "elementy", "elementów"]),
        });
        self.dragged = files;
        // The release is the drag's, whoever had the press.
        self.press_consumed = false;
        let start = GrabStartData { focus: None, button: 0x110, location: pointer.current_location() };
        let meta = SourceMetadata { mime_types: vec!["text/uri-list".into(), "text/plain".into()], dnd_action: DndAction::Copy | DndAction::Move };
        let (dh, seat) = (self.dh.clone(), self.seat.clone());
        start_dnd(&dh, &seat, self, SERIAL_COUNTER.next_serial(), Some(start), None, meta);
    }
}

impl ServerDndGrabHandler for App {
    fn send(&mut self, mime: String, fd: OwnedFd, _seat: Seat<Self>) {
        let files = if self.dragged.is_empty() { &self.dropped } else { &self.dragged };
        let text = match mime.as_str() {
            "text/uri-list" => uri_list(files),
            _ => files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n"),
        };
        crate::screenshot::send_png(fd, std::sync::Arc::new(text.into_bytes()));
    }

    fn dropped(&mut self, _seat: Seat<Self>) {
        self.shell.drag_label = None;
        // The window that took them asks for the list after this.
        self.dropped = std::mem::take(&mut self.dragged);
        // (Not the seat's pointer: it is locked while it lets go.)
        let (x, y) = self.shell.pointer_at();
        let files = self.dropped.clone();
        if !self.cross_over(&files, (x as f64, y as f64)) {
            self.shell.desk_takes_drop(files, x, y);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn addresses_are_escaped() {
        assert_eq!(super::uri_list(&["/a b/ż#.txt".into()]), "file:///a%20b/%C5%BC%23.txt\r\n");
    }
}
