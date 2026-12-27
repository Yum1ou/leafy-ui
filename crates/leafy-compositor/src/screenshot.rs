//! Screenshots, the compositor's part.
//!
//! - `wlr-screencopy` v3: grim, flameshot, OBS (wlrobs), wf-recorder and
//!   xdg-desktop-portal-wlr ask for an output (or a part of one) and get it
//!   copied into their shared-memory buffer after the next frame of that
//!   output. The buffer is the output's own picture (as scanned out); the
//!   client turns it by the output's transform, as the protocol says.
//! - The built-in shot (Print, Super+Print, the Control Center tile): the
//!   picture is turned upright, cut to the area, saved as a compressed PNG
//!   on a worker thread in `Pictures/Screenshots`, put on the clipboard and
//!   shown in the corner (`leafy_shell::shot`).
//!
//! Both read the frame back right after it was drawn; nothing is drawn
//! twice. A request without the cursor leaves the cursor out of that frame.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use leafy_core::layout::Rect;
use leafy_render::png::Image;
use smithay::output::Output;
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::reexports::wayland_server::{
    backend::GlobalId, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};

use crate::App;

/// One `copy` waiting for the next frame of its output.
pub(crate) struct Copy {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    output: String,
    /// Output-local logical area; `None` = all of it.
    region: Option<Rect>,
    cursor: bool,
    damage: bool,
}

/// What a frame object was created for.
pub(crate) struct FrameData {
    output: Option<Output>,
    region: Option<Rect>,
    cursor: bool,
    /// Width, height of the buffer the client must bring.
    size: (u32, u32),
    used: AtomicBool,
}

/// A built-in shot that is due.
pub(crate) struct Shot {
    /// Desktop coordinates; `None` = the screen the pointer is on.
    pub region: Option<Rect>,
    pub at: Instant,
    /// Only the colour of its first pixel is wanted.
    pub color: bool,
}

/// A saved shot: where, and a small copy for the preview; or what failed.
type Saved = Result<(PathBuf, Image, Arc<Vec<u8>>), String>;

pub(crate) struct Screencopy {
    _global: GlobalId,
    pub pending: Vec<Copy>,
    pub shot: Option<Shot>,
    saving: Vec<Receiver<Saved>>,
}

impl Screencopy {
    pub fn new(dh: &DisplayHandle) -> Self {
        Self { _global: dh.create_global::<App, ZwlrScreencopyManagerV1, _>(3, ()), pending: Vec::new(), shot: None, saving: Vec::new() }
    }

    /// A built-in shot of the screen the pointer is on (`region: None`) or
    /// of an area, `delay_ms` from now.
    pub fn request(&mut self, region: Option<Rect>, delay_ms: u32) {
        self.shot = Some(Shot { region, at: Instant::now() + Duration::from_millis(delay_ms as u64), color: false });
    }

    /// The colour at a point of the desktop, once the hint is off the screen.
    pub fn request_color(&mut self, x: f32, y: f32) {
        self.shot = Some(Shot { region: Some(Rect::new(x.floor(), y.floor(), 1.0, 1.0)), at: Instant::now() + Duration::from_millis(80), color: true });
    }

    /// The built-in shot is due on output `name` (`active`: the pointer's).
    fn shot_here(&self, name_rect: Rect, active: bool) -> bool {
        self.shot.as_ref().is_some_and(|s| {
            Instant::now() >= s.at
                && match s.region {
                    None => active,
                    Some(r) => {
                        let i = r.intersection(name_rect);
                        i.w > 0.0 && i.h > 0.0
                    }
                }
        })
    }

    /// This output's next frame must be read back. `rect` is where it sits
    /// in the desktop.
    pub fn wants(&self, output: &str, rect: Rect, active: bool) -> bool {
        self.pending.iter().any(|c| c.output == output) || self.shot_here(rect, active)
    }

    /// …and drawn without the cursor (grim's default; the built-in shot).
    pub fn hide_cursor(&self, output: &str, rect: Rect, active: bool) -> bool {
        self.pending.iter().any(|c| c.output == output && !c.cursor) || self.shot_here(rect, active)
    }

    /// Saved shots, for the shell's preview.
    pub fn poll_saved(&mut self) -> Vec<Saved> {
        let mut out = Vec::new();
        self.saving.retain(|rx| match rx.try_recv() {
            Ok(r) => {
                out.push(r);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
        out
    }
}

/// A frame read back: RGBA rows of the framebuffer as GL reads them (row
/// `y` is window coordinate `y`; for a scanout buffer that is the top row
/// of its memory), the frame's projection (column-major) and its size in
/// the frame's own pixels (after the output's rotation).
pub(crate) struct Readback<'a> {
    pub pixels: &'a [u8],
    pub buffer: (i32, i32),
    pub projection: [f32; 9],
    pub frame: (i32, i32),
}

impl Readback<'_> {
    /// Framebuffer pixel under frame pixel (`x`, `y`): the affine map the GPU
    /// used (projection, then the viewport).
    fn map(&self) -> impl Fn(f32, f32) -> (f32, f32) {
        let p = self.projection;
        let (bw, bh) = (self.buffer.0 as f32, self.buffer.1 as f32);
        move |x, y| {
            let nx = p[0] * x + p[3] * y + p[6];
            let ny = p[1] * x + p[4] * y + p[7];
            ((nx + 1.0) * 0.5 * bw, (ny + 1.0) * 0.5 * bh)
        }
    }

    /// Fill a client's buffer (`bw`×`bh`) with frame-pixel rectangle `r`
    /// as `wl_output` transform `t` says the buffer holds it (transform 90:
    /// the picture turned a quarter counter-clockwise). Built from the
    /// upright picture, so it does not depend on how the renderer laid the
    /// scanout out. `put(x, y, rgba)` writes one buffer pixel.
    fn protocol_buffer(&self, r: Rect, t: smithay::utils::Transform, (bw, bh): (u32, u32), mut put: impl FnMut(u32, u32, [u8; 4])) {
        use smithay::utils::Transform as T;
        let (w, h) = (r.w.round().max(1.0) as i64, r.h.round().max(1.0) as i64);
        let m = self.map();
        let (o, dx, dy) = (m(r.x + 0.5, r.y + 0.5), m(r.x + 1.5, r.y + 0.5), m(r.x + 0.5, r.y + 1.5));
        let (sx, sy) = ((dx.0 - o.0, dx.1 - o.1), (dy.0 - o.0, dy.1 - o.1));
        let (fbw, fbh) = self.buffer;
        for by in 0..bh as i64 {
            for bx in 0..bw as i64 {
                // Buffer pixel → upright pixel (the inverse of `t`).
                let (lx, ly) = match t {
                    T::_90 => (w - 1 - by, bx),
                    T::_180 => (w - 1 - bx, h - 1 - by),
                    T::_270 => (by, h - 1 - bx),
                    T::Flipped => (w - 1 - bx, by),
                    T::Flipped90 => (by, bx),
                    T::Flipped180 => (bx, h - 1 - by),
                    T::Flipped270 => (w - 1 - by, h - 1 - bx),
                    T::Normal => (bx, by),
                };
                if lx < 0 || ly < 0 || lx >= w || ly >= h {
                    continue;
                }
                let fx = (o.0 + sx.0 * lx as f32 + sy.0 * ly as f32).floor() as i32;
                let fy = (o.1 + sx.1 * lx as f32 + sy.1 * ly as f32).floor() as i32;
                if fx < 0 || fy < 0 || fx >= fbw || fy >= fbh {
                    continue;
                }
                let i = ((fy * fbw + fx) * 4) as usize;
                put(bx as u32, by as u32, [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2], 255]);
            }
        }
    }

    /// The upright picture of a frame-pixel rectangle, RGBA.
    fn upright(&self, r: Rect) -> Image {
        let (w, h) = (r.w.round().max(1.0) as u32, r.h.round().max(1.0) as u32);
        let m = self.map();
        let (o, dx, dy) = (m(r.x + 0.5, r.y + 0.5), m(r.x + 1.5, r.y + 0.5), m(r.x + 0.5, r.y + 1.5));
        let (sx, sy) = ((dx.0 - o.0, dx.1 - o.1), (dy.0 - o.0, dy.1 - o.1));
        let (bw, bh) = self.buffer;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let bx = (o.0 + sx.0 * x as f32 + sy.0 * y as f32).floor() as i32;
                let by = (o.1 + sx.1 * x as f32 + sy.1 * y as f32).floor() as i32;
                if bx < 0 || by < 0 || bx >= bw || by >= bh {
                    continue;
                }
                let src = ((by * bw + bx) * 4) as usize;
                let dst = ((y * w + x) * 4) as usize;
                rgba[dst..dst + 4].copy_from_slice(&self.pixels[src..src + 4]);
                rgba[dst + 3] = 255;
            }
        }
        Image { width: w, height: h, rgba }
    }
}

impl App {
    /// Output `name` was just drawn and read back (`rb`). `rect` is where it
    /// sits in the desktop, `scale` its scale; `active`: the pointer is on
    /// it. Answers its copies and takes a due built-in shot.
    pub(crate) fn deliver_screencopy(&mut self, name: &str, rect: Rect, scale: f32, active: bool, rb: &Readback<'_>) {
        let transform = self.outputs.iter().find(|o| o.name() == name).map_or(smithay::utils::Transform::Normal, |o| o.current_transform());
        let now = monotonic();
        let copies: Vec<Copy> = {
            let (mine, rest) = std::mem::take(&mut self.screencopy.pending).into_iter().partition(|c| c.output == name);
            self.screencopy.pending = rest;
            mine
        };
        for c in copies {
            let area = c.region.map_or(Rect::new(0.0, 0.0, rb.frame.0 as f32, rb.frame.1 as f32), |r| {
                Rect::new(r.x * scale, r.y * scale, r.w * scale, r.h * scale)
            });
            let mut size = (0u32, 0u32);
            let ok = smithay::wayland::shm::with_buffer_contents_mut(&c.buffer, |ptr, len, data| {
                let (stride, offset) = (data.stride as usize, data.offset as usize);
                if offset + stride * data.height as usize > len {
                    return false;
                }
                let dst = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
                size = (data.width as u32, data.height as u32);
                rb.protocol_buffer(area, transform, size, |x, y, p| {
                    // wl_shm XRGB/ARGB8888 is B, G, R, A in memory.
                    let d = offset + y as usize * stride + x as usize * 4;
                    dst[d..d + 4].copy_from_slice(&[p[2], p[1], p[0], 255]);
                });
                true
            })
            .unwrap_or(false);
            let (w, h) = size;
            if !ok {
                c.frame.failed();
                continue;
            }
            c.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
            if c.damage {
                c.frame.damage(0, 0, w, h);
            }
            let secs = now.as_secs();
            c.frame.ready((secs >> 32) as u32, secs as u32, now.subsec_nanos());
        }

        if !self.screencopy.shot_here(rect, active) {
            return;
        }
        let shot = self.screencopy.shot.take().expect("due");
        // The area on this output, in its frame pixels.
        let local = shot.region.map_or(Rect::new(0.0, 0.0, rect.w, rect.h), |r| {
            let i = r.intersection(rect);
            Rect::new(i.x - rect.x, i.y - rect.y, i.w, i.h)
        });
        let area = Rect::new(local.x * scale, local.y * scale, local.w * scale, local.h * scale);
        let image = rb.upright(area);
        if shot.color {
            if let Some(p) = image.rgba.get(..3) {
                self.shell.launch_app("picker", Some(&format!("#{:02x}{:02x}{:02x}", p[0], p[1], p[2])));
            }
            return;
        }
        self.shell.screenshot_taken();
        let path = leafy_shell::shot::shot_path(&leafy_shell::datetime::DateTime::now());
        let (tx, rx) = channel();
        self.screencopy.saving.push(rx);
        std::thread::Builder::new()
            .name("screenshot".into())
            .spawn(move || {
                let result = (|| -> Saved {
                    let png = leafy_render::png::encode_png(image.width, image.height, &image.rgba);
                    if let Some(dir) = path.parent() {
                        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                    }
                    std::fs::write(&path, &png).map_err(|e| format!("{}: {e}", path.display()))?;
                    let k = (360.0 / image.width.max(1) as f32).min(1.0);
                    let thumb = leafy_render::png::resize_cover(
                        &image,
                        ((image.width as f32 * k).round() as u32).max(1),
                        ((image.height as f32 * k).round() as u32).max(1),
                    );
                    Ok((path, thumb, Arc::new(png)))
                })();
                let _ = tx.send(result);
            })
            .ok();
    }

    /// Saved shots go to the shell's preview and onto the clipboard.
    pub(crate) fn finish_screenshots(&mut self) {
        for saved in self.screencopy.poll_saved() {
            match saved {
                Ok((path, thumb, png)) => {
                    self.shell.screenshot_saved(path, Arc::new(thumb));
                    let dh = self.dh.clone();
                    smithay::wayland::selection::data_device::set_data_device_selection(
                        &dh,
                        &self.seat,
                        vec!["image/png".into()],
                        Some(png),
                    );
                }
                Err(err) => eprintln!("leafyui: screenshot not saved: {err}"),
            }
        }
    }
}

/// Write a server-owned selection (a screenshot) into a client's pipe.
pub(crate) fn send_png(fd: std::os::fd::OwnedFd, png: Arc<Vec<u8>>) {
    std::thread::spawn(move || {
        use std::io::Write;
        let mut file = std::fs::File::from(fd);
        let _ = file.write_all(&png);
    });
}

fn monotonic() -> Duration {
    let t = smithay::utils::Clock::<smithay::utils::Monotonic>::new().now();
    Duration::from(t)
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for App {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, resource: New<ZwlrScreencopyManagerV1>, _: &(), data_init: &mut DataInit<'_, Self>) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for App {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (frame, cursor, output, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput { frame, overlay_cursor, output } => (frame, overlay_cursor != 0, output, None),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion { frame, overlay_cursor, output, x, y, width, height } => {
                (frame, overlay_cursor != 0, output, Some(Rect::new(x as f32, y as f32, width as f32, height as f32)))
            }
            zwlr_screencopy_manager_v1::Request::Destroy => return,
            _ => return,
        };
        let output = Output::from_resource(&output);
        let size = output.as_ref().and_then(|o| frame_size(o, region));
        let frame = data_init.init(
            frame,
            FrameData { output: output.clone(), region, cursor, size: size.unwrap_or((0, 0)), used: AtomicBool::new(false) },
        );
        let Some((w, h)) = size else {
            frame.failed();
            return;
        };
        frame.buffer(wl_shm::Format::Xrgb8888, w, h, w * 4);
        if frame.version() >= 3 {
            frame.buffer_done();
        }
        let _ = state;
    }
}

/// The buffer a copy of `region` (output-local logical; `None` = all) of
/// `output` needs: physical pixels in the output's own orientation.
fn frame_size(output: &Output, region: Option<Rect>) -> Option<(u32, u32)> {
    let mode = output.current_mode()?;
    let transform = output.current_transform();
    let scale = output.current_scale().fractional_scale() as f32;
    let full = transform.transform_size(mode.size);
    let (w, h) = match region {
        None => (full.w, full.h),
        Some(r) => {
            let logical_w = full.w as f32 / scale;
            let logical_h = full.h as f32 / scale;
            let r = r.intersection(Rect::new(0.0, 0.0, logical_w, logical_h));
            if r.w <= 0.0 || r.h <= 0.0 {
                return None;
            }
            ((r.w * scale).round() as i32, (r.h * scale).round() as i32)
        }
    };
    // Frame pixels → the buffer's orientation (90°/270° swap the sides).
    let s = transform.transform_size(smithay::utils::Size::<i32, smithay::utils::Physical>::from((w, h)));
    (s.w > 0 && s.h > 0).then_some((s.w as u32, s.h as u32))
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for App {
    fn request(
        state: &mut Self,
        _: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            zwlr_screencopy_frame_v1::Request::Destroy => return,
            _ => return,
        };
        if data.used.swap(true, Ordering::SeqCst) {
            frame.post_error(zwlr_screencopy_frame_v1::Error::AlreadyUsed, "frame already copied");
            return;
        }
        let Some(output) = data.output.as_ref() else {
            frame.failed();
            return;
        };
        let fits = smithay::wayland::shm::with_buffer_contents(&buffer, |_, len, b| {
            b.width as u32 == data.size.0
                && b.height as u32 == data.size.1
                && b.stride as u32 >= data.size.0 * 4
                && (b.offset as usize + b.stride as usize * b.height as usize) <= len
                && matches!(b.format, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888)
        })
        .unwrap_or(false);
        if !fits {
            frame.post_error(zwlr_screencopy_frame_v1::Error::InvalidBuffer, "buffer does not match the advertised one");
            return;
        }
        state.screencopy.pending.push(Copy {
            frame: frame.clone(),
            buffer,
            output: output.name(),
            region: data.region,
            cursor: data.cursor,
            damage,
        });
        // Draw that output again soon, so the copy is answered.
        state.client_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_screen_comes_out_upright() {
        // A 4×2 framebuffer (rows top first) shown turned 90°: the frame is
        // 2×4. Projection of a frame turned a quarter (as in window_glass's
        // test): frame x runs along framebuffer y.
        let mut px = Vec::new();
        for y in 0..2u8 {
            for x in 0..4u8 {
                px.extend_from_slice(&[x, y, 0, 255]);
            }
        }
        let p = [0.0, 2.0 / 2.0, 0.0, 2.0 / 4.0, 0.0, 0.0, -1.0, -1.0, 1.0];
        let rb = Readback { pixels: &px, buffer: (4, 2), projection: p, frame: (2, 4) };
        let img = rb.upright(Rect::new(0.0, 0.0, 2.0, 4.0));
        assert_eq!((img.width, img.height), (2, 4));
        // Frame (fx, fy) shows framebuffer (fy, fx).
        for fy in 0..4u32 {
            for fx in 0..2u32 {
                let i = ((fy * 2 + fx) * 4) as usize;
                assert_eq!((img.rgba[i], img.rgba[i + 1]), (fy as u8, fx as u8), "at {fx},{fy}");
            }
        }
        // As a client's buffer for a screen turned 90°: the upright picture
        // turned a quarter counter-clockwise (4×2), and back.
        let mut buf = vec![[0u8; 2]; 8];
        rb.protocol_buffer(Rect::new(0.0, 0.0, 2.0, 4.0), smithay::utils::Transform::_90, (4, 2), |x, y, p| {
            buf[(y * 4 + x) as usize] = [p[0], p[1]];
        });
        // Its top-left is the upright picture's top-right (frame 1,0).
        assert_eq!(buf[0], [img.rgba[4], img.rgba[5]]);
        // Its bottom-left is the upright top-left.
        assert_eq!(buf[4], [img.rgba[0], img.rgba[1]]);
    }
}
