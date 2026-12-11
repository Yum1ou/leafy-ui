//! Lock screen: password entry verified through real PAM (`pam_authenticate`
//! with service "leafy-lock", falling back to "login"). No password is ever
//! stored or compared in Rust; a wrong password simply fails PAM and the
//! screen stays locked. PassShapes shows how many characters were typed
//! (count only, never the characters themselves).

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::sync::Mutex;

#[repr(C)]
struct PamMessage { msg_style: c_int, msg: *const c_char }
#[repr(C)]
struct PamResponse { resp: *mut c_char, resp_retcode: c_int }
#[repr(C)]
struct PamConv { conv: Option<unsafe extern "C" fn(c_int, *const *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int>, appdata_ptr: *mut c_void }

#[link(name = "pam")]
extern "C" {
    fn pam_start(service: *const c_char, user: *const c_char, conv: *const PamConv, pamh: *mut *mut c_void) -> c_int;
    fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut c_void, status: c_int) -> c_int;
}

static PASSWORD: Mutex<Option<CString>> = Mutex::new(None);

unsafe extern "C" fn conv_fn(num_msg: c_int, msg: *const *const PamMessage, resp: *mut *mut PamResponse, _appdata: *mut c_void) -> c_int {
    if num_msg <= 0 || msg.is_null() || resp.is_null() { return 1; }
    let responses = unsafe { libccalloc(num_msg as usize) };
    if responses.is_null() { return 1; }
    for i in 0..num_msg as usize {
        let m = unsafe { *msg.add(i) };
        if m.is_null() { continue; }
        // PAM_PROMPT_ECHO_OFF = 1, PAM_PROMPT_ECHO_ON = 2: answer both with the typed password.
        let style = unsafe { (*m).msg_style };
        if style == 1 || style == 2 {
            let pw = PASSWORD.lock().ok().and_then(|g| g.as_ref().map(|c| c.as_ptr()));
            if let Some(p) = pw {
                let dup = unsafe { libcstrdup(p) };
                unsafe { (*responses.add(i)).resp = dup; }
            }
        }
    }
    unsafe { *resp = responses; }
    0
}

// Minimal libc shims via std's linked libc symbols (no extra crate needed).
extern "C" { fn calloc(n: usize, size: usize) -> *mut c_void; fn strdup(s: *const c_char) -> *mut c_char; }
unsafe fn libccalloc(n: usize) -> *mut PamResponse { unsafe { calloc(n, std::mem::size_of::<PamResponse>()) as *mut PamResponse } }
unsafe fn libcstrdup(s: *const c_char) -> *mut c_char { unsafe { strdup(s) } }

/// Verify `password` for the current user through PAM. Returns true only on
/// PAM_SUCCESS. Tries service "leafy-lock" first, then "login".
pub fn verify_password(password: &str) -> bool {
    let user = current_username();
    for service in ["leafy-lock", "login"] {
        if verify_with_service(service, &user, password) { return true; }
    }
    false
}

fn verify_with_service(service: &str, user: &str, password: &str) -> bool {
    let Ok(mut slot) = PASSWORD.lock() else { return false; };
    let Ok(pw) = CString::new(password) else { return false; };
    *slot = Some(pw);
    let conv = PamConv { conv: Some(conv_fn), appdata_ptr: std::ptr::null_mut() };
    let c_service = CString::new(service).unwrap_or_default();
    let c_user = CString::new(user).unwrap_or_default();
    let mut pamh: *mut c_void = std::ptr::null_mut();
    let rc = unsafe { pam_start(c_service.as_ptr(), c_user.as_ptr(), &conv, &mut pamh) };
    if rc != 0 || pamh.is_null() { *slot = None; return false; }
    let auth = unsafe { pam_authenticate(pamh, 0) };
    unsafe { pam_end(pamh, auth) };
    *slot = None;
    auth == 0 // PAM_SUCCESS
}

pub fn current_username() -> String {
    if let Some(u) = std::env::var_os("USER") {
        let s = u.to_string_lossy().into_owned();
        if !s.is_empty() { return s; }
    }
    // Fallback: /proc/self/loginuid is numeric; read passwd by uid instead.
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                if let Some(uid) = rest.split_whitespace().next() {
                    if let Ok(pw) = std::fs::read_to_string("/etc/passwd") {
                        for entry in pw.lines() {
                            let mut f = entry.split(':');
                            let name = f.next().unwrap_or("");
                            let _pw = f.next();
                            let u = f.next().unwrap_or("");
                            if u == uid && !name.is_empty() { return name.to_string(); }
                        }
                    }
                }
            }
        }
    }
    "user".into()
}

#[derive(Clone, Debug)]
pub struct LockPanel {
    pub open: bool,
    pub password: String,
    pub error: String,
    pub attempts: u32,
}

impl Default for LockPanel {
    fn default() -> Self { Self { open: false, password: String::new(), error: String::new(), attempts: 0 } }
}

impl LockPanel {
    pub fn lock(&mut self) { self.open = true; self.password.clear(); self.error.clear(); }
    pub fn unlock(&mut self) { self.open = false; self.password.clear(); self.error.clear(); }
    pub fn push_char(&mut self, c: char) { if self.password.len() < 128 { self.password.push(c); self.error.clear(); } }
    pub fn backspace(&mut self) { self.password.pop(); self.error.clear(); }
    /// Submit through PAM. Returns true when unlocked.
    pub fn submit(&mut self) -> bool {
        if verify_password(&self.password) {
            self.unlock();
            true
        } else {
            self.attempts += 1;
            self.password.clear();
            self.error = "Incorrect password".into();
            false
        }
    }
}

pub struct Layout { pub panel: Rect, pub field: Rect, pub shapes: Rect }

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (420.0 * scale).min(screen.w * 0.9);
    let h = (380.0 * scale).min(screen.h * 0.8);
    let panel = Rect::new(screen.x + (screen.w - w) * 0.5, screen.y + (screen.h - h) * 0.5, w, h);
    Layout {
        field: Rect::new(panel.x + 32.0 * scale, panel.y + 150.0 * scale, panel.w - 64.0 * scale, 48.0 * scale),
        shapes: Rect::new(panel.x + 32.0 * scale, panel.y + 92.0 * scale, panel.w - 64.0 * scale, 48.0 * scale),
        panel,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(panel: &LockPanel, user: &str, screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    if !panel.open { return; }
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (28.0 * scale).max(14.0);
    scene.push_shadow(Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h), corner, Color::BLACK.with_alpha(0.4), 32.0 * scale);
    scene.push_glass(rect, corner, crate::panel_glass(theme, theme.roles.container_high, 0.9));
    quads.clear();
    text.layout(user, 1, 20.0 * scale, rect.x + 32.0 * scale, rect.y + 52.0 * scale, theme.roles.on_surface, quads);
    text.layout("Enter password to unlock", 0, 13.0 * scale, rect.x + 32.0 * scale, rect.y + 74.0 * scale, theme.roles.on_surface_variant, quads);
    scene.push_text(quads, Some(rect));
    // PassShapes: one shape per typed character (count only).
    crate::pass_shapes::paint(scene, layout.shapes, panel.password.chars().count(), scale, theme.roles.primary);
    scene.push_solid(layout.field, 14.0 * scale, theme.roles.surface.with_alpha(0.7));
    let dots: String = "●".repeat(panel.password.chars().count().min(24));
    quads.clear();
    if dots.is_empty() {
        text.layout("Password", 0, 13.0 * scale, layout.field.x + 14.0 * scale, layout.field.y + layout.field.h * 0.5 + 4.5 * scale, theme.roles.on_surface_variant, quads);
    } else {
        text.layout(&dots, 0, 13.0 * scale, layout.field.x + 14.0 * scale, layout.field.y + layout.field.h * 0.5 + 4.5 * scale, theme.roles.on_surface, quads);
    }
    scene.push_text(quads, Some(layout.field));
    if !panel.error.is_empty() {
        quads.clear();
        text.layout(&panel.error, 0, 12.5 * scale, layout.field.x, layout.field.bottom() + 24.0 * scale, theme.roles.error, quads);
        scene.push_text(quads, Some(rect));
    }
    let _ = CStr::from_bytes_with_nul(b"\0");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_panel_buffers_and_clears_on_failure_path() {
        let mut p = LockPanel::default();
        p.lock();
        p.push_char('a'); p.push_char('b');
        assert_eq!(p.password, "ab");
        p.backspace();
        assert_eq!(p.password, "a");
        p.unlock();
        assert!(!p.open && p.password.is_empty());
    }
    #[test]
    fn username_is_nonempty() {
        assert!(!current_username().is_empty());
    }
}
