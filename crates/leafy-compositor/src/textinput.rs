//! `zwp_text_input_v3` served by the compositor itself, for the shell's
//! on-screen keyboard (Smithay's version only talks to an external input
//! method client and drops every request without one).
//!
//! A client creates a text input per seat; the compositor sends `enter` /
//! `leave` with keyboard focus. When a text field gets focus the client
//! `enable`s and `commit`s: the shell then decides whether to show the
//! keyboard (touch, pen or pad was used last). Keys come back as
//! `commit_string` + `done`; Backspace, Enter and the arrows go as key
//! events, which every client understands.

use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::{
    zwp_text_input_manager_v3::{self, ZwpTextInputManagerV3},
    zwp_text_input_v3::{self, ContentHint, ContentPurpose, ZwpTextInputV3},
};
use smithay::reexports::wayland_server::{
    backend::GlobalId, protocol::wl_surface::WlSurface, Client, DataInit, Dispatch, DisplayHandle,
    GlobalDispatch, New, Resource,
};

/// What a text field asked for (`set_content_type`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Field {
    pub purpose: u32,
    pub hint: u32,
}

impl Field {
    pub(crate) fn osk_purpose(&self) -> leafy_shell::osk::Purpose {
        use leafy_shell::osk::Purpose;
        match ContentPurpose::try_from(self.purpose) {
            Ok(ContentPurpose::Digits | ContentPurpose::Number | ContentPurpose::Pin) => Purpose::Digits,
            Ok(ContentPurpose::Phone) => Purpose::Phone,
            Ok(ContentPurpose::Email) => Purpose::Email,
            Ok(ContentPurpose::Url) => Purpose::Url,
            Ok(ContentPurpose::Password) => Purpose::Password,
            _ => Purpose::Text,
        }
    }

    pub(crate) fn auto_capital(&self) -> bool {
        ContentHint::from_bits_truncate(self.hint).intersects(ContentHint::AutoCapitalization | ContentHint::Titlecase)
    }
}

#[derive(Debug, Default, Clone)]
struct State {
    enabled: bool,
    field: Field,
    /// Text before the cursor (`set_surrounding_text`), for auto-capitals.
    before: Option<String>,
}

#[derive(Debug)]
struct Instance {
    obj: ZwpTextInputV3,
    /// Number of `commit` requests (what `done` must echo).
    serial: u32,
    pending: State,
    pending_enable: Option<bool>,
    current: State,
    entered: Option<WlSurface>,
}

/// What changed since the compositor last looked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    /// A text field got focus (or was enabled again).
    Enabled(Field, Option<String>),
    /// The focused field changed state (the user tapped into it again).
    Updated(Field, Option<String>),
    Disabled,
}

#[derive(Debug, Default)]
pub(crate) struct TextInputs {
    list: Vec<Instance>,
    focus: Option<WlSurface>,
    pub(crate) events: Vec<Event>,
}

pub(crate) struct TextInputGlobal {
    _global: GlobalId,
}

impl TextInputGlobal {
    pub(crate) fn new<D>(dh: &DisplayHandle) -> Self
    where
        D: GlobalDispatch<ZwpTextInputManagerV3, ()> + 'static,
    {
        Self { _global: dh.create_global::<D, ZwpTextInputManagerV3, ()>(1, ()) }
    }
}

impl TextInputs {
    /// Keyboard focus moved: `leave` the old surface, `enter` the new one.
    pub(crate) fn set_focus(&mut self, surface: Option<WlSurface>) {
        if self.focus == surface {
            return;
        }
        let was_enabled = self.active().is_some();
        for ti in &mut self.list {
            if let Some(old) = ti.entered.take() {
                if old.is_alive() {
                    ti.obj.leave(&old);
                }
                ti.current.enabled = false;
            }
        }
        self.focus = surface.filter(|s| s.is_alive());
        if let Some(s) = self.focus.clone() {
            for ti in &mut self.list {
                if ti.obj.id().same_client_as(&s.id()) {
                    ti.obj.enter(&s);
                    ti.entered = Some(s.clone());
                }
            }
        }
        if was_enabled {
            self.events.push(Event::Disabled);
        }
    }

    fn active(&self) -> Option<&Instance> {
        let focus = self.focus.as_ref()?;
        self.list.iter().find(|ti| ti.current.enabled && ti.entered.as_ref() == Some(focus))
    }

    /// The focused, enabled field and the text before its cursor.
    pub(crate) fn active_field(&self) -> Option<(Field, Option<String>)> {
        self.active().map(|ti| (ti.current.field, ti.current.before.clone()))
    }

    /// Type `text` into the focused field. `false`: no field wants it.
    pub(crate) fn commit_string(&mut self, text: &str) -> bool {
        let Some(ti) = self.active() else { return false };
        ti.obj.commit_string(Some(text.to_string()));
        ti.obj.done(ti.serial);
        true
    }

    fn add(&mut self, obj: ZwpTextInputV3) {
        let mut entered = None;
        if let Some(s) = self.focus.as_ref() {
            if obj.id().same_client_as(&s.id()) {
                obj.enter(s);
                entered = Some(s.clone());
            }
        }
        self.list.push(Instance { obj, serial: 0, pending: State::default(), pending_enable: None, current: State::default(), entered });
    }

    fn request(&mut self, obj: &ZwpTextInputV3, request: zwp_text_input_v3::Request) {
        let focus = self.focus.clone();
        let Some(ti) = self.list.iter_mut().find(|ti| &ti.obj == obj) else { return };
        match request {
            zwp_text_input_v3::Request::Enable => {
                // Per the protocol, enable resets the state to defaults.
                ti.pending = State::default();
                ti.pending_enable = Some(true);
            }
            zwp_text_input_v3::Request::Disable => ti.pending_enable = Some(false),
            zwp_text_input_v3::Request::SetSurroundingText { text, cursor, .. } => {
                let cut = (cursor.max(0) as usize).min(text.len());
                let cut = (0..=cut).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
                ti.pending.before = Some(text[..cut].to_string());
            }
            zwp_text_input_v3::Request::SetContentType { hint, purpose } => {
                ti.pending.field = Field {
                    hint: hint.into_result().map(|h| h.bits()).unwrap_or(0),
                    purpose: purpose.into_result().map(u32::from).unwrap_or(0),
                };
            }
            zwp_text_input_v3::Request::Commit => {
                ti.serial = ti.serial.wrapping_add(1);
                let focused = ti.entered.is_some() && ti.entered == focus;
                match ti.pending_enable.take() {
                    Some(true) => {
                        ti.current = State { enabled: true, ..ti.pending.clone() };
                        if focused {
                            self.events.push(Event::Enabled(ti.current.field, ti.current.before.clone()));
                        }
                    }
                    Some(false) => {
                        let was = ti.current.enabled;
                        ti.current = State::default();
                        if was && focused {
                            self.events.push(Event::Disabled);
                        }
                    }
                    None if ti.current.enabled => {
                        let before = ti.pending.before.take().or(ti.current.before.take());
                        ti.current.field = ti.pending.field;
                        ti.current.before = before;
                        if focused {
                            self.events.push(Event::Updated(ti.current.field, ti.current.before.clone()));
                        }
                    }
                    None => {}
                }
            }
            zwp_text_input_v3::Request::Destroy => {
                let was = ti.current.enabled && ti.entered.is_some() && ti.entered == focus;
                self.list.retain(|t| &t.obj != obj);
                if was {
                    self.events.push(Event::Disabled);
                }
            }
            _ => {}
        }
    }
}

/// The compositor state that owns the text inputs.
pub(crate) trait TextInputHandler {
    fn text_inputs(&mut self) -> &mut TextInputs;
}

impl<D> GlobalDispatch<ZwpTextInputManagerV3, (), D> for TextInputGlobal
where
    D: GlobalDispatch<ZwpTextInputManagerV3, ()> + Dispatch<ZwpTextInputManagerV3, ()> + Dispatch<ZwpTextInputV3, ()> + TextInputHandler + 'static,
{
    fn bind(_: &mut D, _: &DisplayHandle, _: &Client, resource: New<ZwpTextInputManagerV3>, _: &(), data_init: &mut DataInit<'_, D>) {
        data_init.init(resource, ());
    }
}

impl<D> Dispatch<ZwpTextInputManagerV3, (), D> for TextInputGlobal
where
    D: Dispatch<ZwpTextInputManagerV3, ()> + Dispatch<ZwpTextInputV3, ()> + TextInputHandler + 'static,
{
    fn request(
        state: &mut D,
        _: &Client,
        _: &ZwpTextInputManagerV3,
        request: zwp_text_input_manager_v3::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        if let zwp_text_input_manager_v3::Request::GetTextInput { id, .. } = request {
            let obj = data_init.init(id, ());
            state.text_inputs().add(obj);
        }
    }
}

impl<D> Dispatch<ZwpTextInputV3, (), D> for TextInputGlobal
where
    D: Dispatch<ZwpTextInputV3, ()> + TextInputHandler + 'static,
{
    fn request(
        state: &mut D,
        _: &Client,
        resource: &ZwpTextInputV3,
        request: zwp_text_input_v3::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, D>,
    ) {
        state.text_inputs().request(resource, request);
    }

    fn destroyed(state: &mut D, _: smithay::reexports::wayland_server::backend::ClientId, resource: &ZwpTextInputV3, _: &()) {
        state.text_inputs().list.retain(|t| &t.obj != resource);
    }
}

/// Key presses for `ch` on a US / Polish-programmer keymap, for apps
/// without text-input: (evdev code, modifier held: Shift 42 or AltGr 100).
pub(crate) fn key_for_char(ch: char) -> Option<(u32, Option<u32>)> {
    const SHIFT: Option<u32> = Some(42);
    const ALTGR: Option<u32> = Some(100);
    let letters = "qwertyuiop";
    let row2 = "asdfghjkl";
    let row3 = "zxcvbnm";
    let lower = ch.to_ascii_lowercase();
    let letter = |c: char| -> Option<u32> {
        letters
            .find(c)
            .map(|i| 16 + i as u32)
            .or_else(|| row2.find(c).map(|i| 30 + i as u32))
            .or_else(|| row3.find(c).map(|i| 44 + i as u32))
    };
    if ch.is_ascii_alphabetic() {
        let code = letter(lower)?;
        return Some((code, if ch.is_ascii_uppercase() { SHIFT } else { None }));
    }
    let plain = |c: u32| Some((c, None));
    let shifted = |c: u32| Some((c, SHIFT));
    match ch {
        '1'..='9' => plain(2 + (ch as u32 - '1' as u32)),
        '0' => plain(11),
        ' ' => plain(57),
        '\n' => plain(28),
        '\t' => plain(15),
        '-' => plain(12),
        '=' => plain(13),
        '[' => plain(26),
        ']' => plain(27),
        ';' => plain(39),
        '\'' => plain(40),
        '`' => plain(41),
        '\\' => plain(43),
        ',' => plain(51),
        '.' => plain(52),
        '/' => plain(53),
        '!' => shifted(2),
        '@' => shifted(3),
        '#' => shifted(4),
        '$' => shifted(5),
        '%' => shifted(6),
        '^' => shifted(7),
        '&' => shifted(8),
        '*' => shifted(9),
        '(' => shifted(10),
        ')' => shifted(11),
        '_' => shifted(12),
        '+' => shifted(13),
        '{' => shifted(26),
        '}' => shifted(27),
        ':' => shifted(39),
        '"' => shifted(40),
        '~' => shifted(41),
        '|' => shifted(43),
        '<' => shifted(51),
        '>' => shifted(52),
        '?' => shifted(53),
        // Polish letters: AltGr on the Polish keymap.
        'ą' => Some((30, ALTGR)),
        'ć' => Some((46, ALTGR)),
        'ę' => Some((18, ALTGR)),
        'ł' => Some((38, ALTGR)),
        'ń' => Some((49, ALTGR)),
        'ó' => Some((24, ALTGR)),
        'ś' => Some((31, ALTGR)),
        'ź' => Some((45, ALTGR)),
        'ż' => Some((44, ALTGR)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_map_to_keys_for_apps_without_text_input() {
        assert_eq!(key_for_char('a'), Some((30, None)));
        assert_eq!(key_for_char('Q'), Some((16, Some(42))));
        assert_eq!(key_for_char('m'), Some((50, None)));
        assert_eq!(key_for_char('0'), Some((11, None)));
        assert_eq!(key_for_char('?'), Some((53, Some(42))));
        assert_eq!(key_for_char('ż'), Some((44, Some(100))));
        assert_eq!(key_for_char('€'), None);
    }
}
