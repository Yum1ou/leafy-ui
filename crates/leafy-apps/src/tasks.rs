//! Tasks: a small, real to-do app.
//!
//! Data is stored as tab-separated lines in
//! `$XDG_DATA_HOME/leafyui-tasks.tsv` (fallback `~/.local/share/`). Every add,
//! toggle, priority change and delete is written immediately; nothing lives
//! only in RAM. The panel is keyboard-first and mouse-complete.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub title: String,
    pub done: bool,
    /// 0 low, 1 medium, 2 high.
    pub priority: u8,
}

#[derive(Clone, Debug)]
pub struct TasksPanel {
    pub open: bool,
    pub tasks: Vec<Task>,
    pub draft: String,
    pub selected: usize,
    pub status: String,
    /// (rect, task index) from the last paint.
    pub rows: Vec<(Rect, usize)>,
}

impl Default for TasksPanel {
    fn default() -> Self {
        let mut panel = Self {
            open: false,
            tasks: Vec::new(),
            draft: String::new(),
            selected: 0,
            status: String::new(),
            rows: Vec::new(),
        };
        panel.load();
        panel
    }
}

fn data_file() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("leafyui-tasks.tsv");
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".local/share/leafyui-tasks.tsv")
}

impl TasksPanel {
    pub fn load(&mut self) {
        self.tasks = std::fs::read_to_string(data_file())
            .map(|text| {
                text.lines()
                    .filter_map(|line| {
                        let mut parts = line.splitn(3, '\t');
                        let done = parts.next()? == "1";
                        let priority = parts.next()?.parse::<u8>().unwrap_or(1).min(2);
                        let title = parts.next()?.to_string();
                        if title.trim().is_empty() {
                            None
                        } else {
                            Some(Task { title, done, priority })
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.selected = self.selected.min(self.ordered().len().saturating_sub(1));
    }

    pub fn save(&mut self) {
        let path = data_file();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let body = self
            .tasks
            .iter()
            .map(|t| format!("{}\t{}\t{}", u8::from(t.done), t.priority, t.title))
            .collect::<Vec<_>>()
            .join("\n");
        if let Err(e) = std::fs::write(path, body) {
            self.status = format!("Save failed: {e}");
        }
    }

    /// Incomplete first, then completed in insertion order.
    pub fn ordered(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self.tasks.iter().enumerate().map(|(i, _)| i).collect();
        out.sort_by_key(|i| self.tasks[*i].done);
        out
    }

    pub fn add(&mut self) {
        let title = self.draft.trim().to_string();
        if title.is_empty() {
            return;
        }
        self.tasks.push(Task {
            title,
            done: false,
            priority: 1,
        });
        self.draft.clear();
        self.status.clear();
        self.selected = self.ordered().len().saturating_sub(1);
        self.save();
    }

    pub fn toggle(&mut self, index: usize) {
        if let Some(task) = self.tasks.get_mut(index) {
            task.done = !task.done;
            self.save();
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.tasks.len() {
            self.tasks.remove(index);
            let len = self.ordered().len();
            self.selected = self.selected.min(len.saturating_sub(1));
            self.save();
        }
    }

    pub fn cycle_priority(&mut self, index: usize) {
        if let Some(task) = self.tasks.get_mut(index) {
            task.priority = (task.priority + 1) % 3;
            self.save();
        }
    }

    pub fn toggle_selected(&mut self) {
        if let Some(index) = self.ordered().get(self.selected).copied() {
            self.toggle(index);
        }
    }

    pub fn remove_selected(&mut self) {
        if let Some(index) = self.ordered().get(self.selected).copied() {
            self.remove(index);
        }
    }

    pub fn cycle_selected_priority(&mut self) {
        if let Some(index) = self.ordered().get(self.selected).copied() {
            self.cycle_priority(index);
        }
    }

    pub fn move_sel(&mut self, delta: i32) {
        let len = self.ordered().len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as i32 + delta).clamp(0, len as i32 - 1) as usize;
    }

    pub fn push_char(&mut self, ch: char) {
        if self.draft.chars().count() < 160 {
            self.draft.push(ch);
        }
    }

    pub fn backspace(&mut self) {
        self.draft.pop();
    }

    pub fn done_count(&self) -> usize {
        self.tasks.iter().filter(|t| t.done).count()
    }
}

pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub input: Rect,
    pub progress: Rect,
    pub list: Rect,
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let w = (720.0 * scale).min(screen.w * 0.92);
    let h = (560.0 * scale).min(screen.h * 0.86);
    let panel = Rect::new(
        screen.x + (screen.w - w) * 0.5,
        screen.y + (screen.h - h) * 0.5,
        w,
        h,
    );
    let pad = 22.0 * scale;
    Layout {
        close: Rect::new(
            panel.right() - 42.0 * scale,
            panel.y + 14.0 * scale,
            28.0 * scale,
            28.0 * scale,
        ),
        input: Rect::new(
            panel.x + pad,
            panel.y + 96.0 * scale,
            panel.w - pad * 2.0,
            46.0 * scale,
        ),
        progress: Rect::new(panel.x + pad, panel.y + 70.0 * scale, panel.w - pad * 2.0, 6.0 * scale),
        list: Rect::new(
            panel.x + pad,
            panel.y + 158.0 * scale,
            panel.w - pad * 2.0,
            panel.bottom() - (panel.y + 158.0 * scale) - pad,
        ),
        panel,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TasksHit {
    Close,
    Input,
    Row(usize),
    Check(usize),
    Priority(usize),
    Delete(usize),
    Outside,
    Chrome,
}

pub fn hit(panel: &TasksPanel, layout: &Layout, x: f32, y: f32) -> TasksHit {
    if !layout.panel.contains(x, y) {
        return TasksHit::Outside;
    }
    if layout.close.contains(x, y) {
        return TasksHit::Close;
    }
    if layout.input.contains(x, y) {
        return TasksHit::Input;
    }
    for (rect, index) in &panel.rows {
        if !rect.contains(x, y) {
            continue;
        }
        let checkbox = Rect::new(rect.x + 12.0, rect.y + rect.h * 0.5 - 11.0, 22.0, 22.0);
        let delete = Rect::new(rect.right() - 38.0, rect.y + rect.h * 0.5 - 12.0, 24.0, 24.0);
        let priority = Rect::new(rect.right() - 116.0, rect.y + rect.h * 0.5 - 11.0, 64.0, 22.0);
        if checkbox.contains(x, y) {
            return TasksHit::Check(*index);
        }
        if delete.contains(x, y) {
            return TasksHit::Delete(*index);
        }
        if priority.contains(x, y) {
            return TasksHit::Priority(*index);
        }
        return TasksHit::Row(*index);
    }
    TasksHit::Chrome
}

fn priority(level: u8) -> (&'static str, Color) {
    match level {
        2 => ("High", Color::rgb(0xff, 0x6b, 0x6b)),
        0 => ("Low", Color::rgb(0x7c, 0xc4, 0xff)),
        _ => ("Medium", Color::rgb(0xff, 0xc8, 0x6b)),
    }
}

fn fit(text: &TextEngine, value: &str, px: f32, max_width: f32) -> String {
    if text.measure(value, 0, px) <= max_width {
        return value.to_string();
    }
    let mut out = String::new();
    for ch in value.chars() {
        if text.measure(&format!("{out}{ch}…"), 0, px) > max_width {
            break;
        }
        out.push(ch);
    }
    format!("{out}…")
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &mut TasksPanel,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !panel.open {
        return;
    }
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (26.0 * scale).max(12.0);
    scene.push_shadow(
        Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.35),
        28.0 * scale,
    );
    scene.push_glass(rect, corner, theme.panel_glass(theme.roles.surface, 0.94));

    quads.clear();
    text.layout(
        "Tasks",
        1,
        18.0 * scale,
        rect.x + 22.0 * scale,
        rect.y + 36.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    let total = panel.tasks.len();
    let done = panel.done_count();
    let summary = format!("{done}/{total} done");
    let width = text.measure(&summary, 0, 11.0 * scale);
    text.layout(
        &summary,
        0,
        11.0 * scale,
        rect.x + 22.0 * scale + text.measure("Tasks", 1, 18.0 * scale) + 14.0 * scale,
        rect.y + 36.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    let _ = width;
    scene.push_text(quads, Some(rect));

    scene.push_solid(
        layout.close,
        layout.close.h * 0.5,
        theme.roles.container_high.with_alpha(0.65),
    );
    quads.clear();
    let xw = text.measure("×", 1, 14.0 * scale);
    text.layout(
        "×",
        1,
        14.0 * scale,
        layout.close.x + (layout.close.w - xw) * 0.5,
        layout.close.y + layout.close.h * 0.5 + 5.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    scene.push_text(quads, Some(layout.close));

    // Progress.
    scene.push_solid(
        layout.progress,
        layout.progress.h * 0.5,
        theme.roles.container_high.with_alpha(0.7),
    );
    let fraction = if total == 0 { 0.0 } else { done as f32 / total as f32 };
    if fraction > 0.0 {
        scene.push_solid(
            Rect::new(
                layout.progress.x,
                layout.progress.y,
                (layout.progress.w * fraction).max(6.0 * scale),
                layout.progress.h,
            ),
            layout.progress.h * 0.5,
            theme.roles.primary,
        );
    }

    // Input.
    scene.push_solid(
        layout.input,
        14.0 * scale,
        theme.roles.container_low.with_alpha(0.85),
    );
    quads.clear();
    let (input_text, input_color) = if panel.draft.is_empty() {
        ("Add a task and press Enter", theme.roles.on_surface_variant)
    } else {
        (panel.draft.as_str(), theme.roles.on_surface)
    };
    text.layout(
        input_text,
        0,
        13.0 * scale,
        layout.input.x + 16.0 * scale,
        layout.input.y + layout.input.h * 0.5 + 5.0 * scale,
        input_color,
        quads,
    );
    if !panel.draft.is_empty() {
        let caret_x = layout.input.x + 16.0 * scale + text.measure(&panel.draft, 0, 13.0 * scale);
        scene.push_solid(
            Rect::new(
                caret_x + 1.0 * scale,
                layout.input.y + 12.0 * scale,
                2.0 * scale,
                22.0 * scale,
            ),
            1.0,
            theme.roles.primary,
        );
    }
    scene.push_text(quads, Some(layout.input));

    panel.rows.clear();
    let row_h = 54.0 * scale;
    let fit_rows = ((layout.list.h) / row_h).floor().max(1.0) as usize;
    let ordered = panel.ordered();
    if ordered.is_empty() {
        let center = layout.list.x + layout.list.w * 0.5;
        quads.clear();
        text.layout(
            "Nothing here yet",
            1,
            15.0 * scale,
            center - text.measure("Nothing here yet", 1, 15.0 * scale) * 0.5,
            layout.list.y + 64.0 * scale,
            theme.roles.on_surface,
            quads,
        );
        text.layout(
            "Type above — Enter adds the first task",
            0,
            11.0 * scale,
            center - text.measure("Type above — Enter adds the first task", 0, 11.0 * scale) * 0.5,
            layout.list.y + 86.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(layout.list));
    }
    let start = panel.selected.saturating_sub(fit_rows.saturating_sub(1));
    let mut y = layout.list.y;
    for (row_index, &task_index) in ordered.iter().enumerate().skip(start).take(fit_rows) {
        let Some(task) = panel.tasks.get(task_index) else {
            continue;
        };
        let row = Rect::new(layout.list.x, y, layout.list.w, row_h - 6.0 * scale);
        panel.rows.push((row, task_index));
        scene.push_solid(
            row,
            14.0 * scale,
            if row_index == panel.selected {
                theme.roles.primary.with_alpha(0.16)
            } else {
                theme.roles.container_low.with_alpha(0.55)
            },
        );

        // Checkbox.
        let check = Rect::new(
            row.x + 12.0 * scale,
            row.y + row.h * 0.5 - 11.0 * scale,
            22.0 * scale,
            22.0 * scale,
        );
        scene.push_solid(
            check,
            7.0 * scale,
            if task.done {
                theme.roles.primary
            } else {
                theme.roles.container_high
            },
        );
        if task.done {
            quads.clear();
            let cw = text.measure("x", 1, 12.0 * scale);
            text.layout(
                "x",
                1,
                12.0 * scale,
                check.x + (check.w - cw) * 0.5,
                check.y + check.h * 0.5 + 4.0 * scale,
                theme.roles.on_primary,
                quads,
            );
            scene.push_text(quads, Some(check));
        }

        quads.clear();
        let title_color = if task.done {
            theme.roles.on_surface_variant.with_alpha(0.65)
        } else {
            theme.roles.on_surface
        };
        text.layout(
            &fit(text, &task.title, 13.0 * scale, row.w - 230.0 * scale),
            0,
            13.0 * scale,
            row.x + 46.0 * scale,
            row.y + row.h * 0.5 + 5.0 * scale,
            title_color,
            quads,
        );

        // Priority pill.
        let (label, color) = priority(task.priority);
        let pill = Rect::new(
            row.right() - 116.0 * scale,
            row.y + row.h * 0.5 - 11.0 * scale,
            64.0 * scale,
            22.0 * scale,
        );
        scene.push_solid(pill, pill.h * 0.5, color.with_alpha(0.16));
        let pw = text.measure(label, 1, 9.5 * scale);
        text.layout(
            label,
            1,
            9.5 * scale,
            pill.x + (pill.w - pw) * 0.5,
            pill.y + pill.h * 0.5 + 3.5 * scale,
            color,
            quads,
        );

        // Delete.
        let delete = Rect::new(
            row.right() - 38.0 * scale,
            row.y + row.h * 0.5 - 12.0 * scale,
            24.0 * scale,
            24.0 * scale,
        );
        let dw = text.measure("×", 1, 13.0 * scale);
        text.layout(
            "×",
            1,
            13.0 * scale,
            delete.x + (delete.w - dw) * 0.5,
            delete.y + delete.h * 0.5 + 4.5 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(row));
        y += row_h;
    }

    if !panel.status.is_empty() {
        quads.clear();
        text.layout(
            &panel.status,
            0,
            10.0 * scale,
            layout.list.x,
            layout.list.bottom() - 2.0 * scale,
            theme.roles.error,
            quads,
        );
        scene.push_text(quads, Some(rect));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_panel() -> TasksPanel {
        let mut p = TasksPanel::default();
        p.tasks.clear();
        p
    }

    #[test]
    fn adds_toggles_and_orders_tasks() {
        let mut p = temp_panel();
        p.draft = "First".into();
        p.add();
        p.draft = "Second".into();
        p.add();
        assert_eq!(p.tasks.len(), 2);
        let first = p.ordered()[0];
        p.toggle(first);
        assert!(p.tasks[first].done);
        assert_eq!(*p.ordered().last().unwrap(), first);
        assert_eq!(p.done_count(), 1);
    }

    #[test]
    fn priorities_cycle_and_remove_works() {
        let mut p = temp_panel();
        p.draft = "Task".into();
        p.add();
        p.cycle_selected_priority();
        assert_eq!(p.tasks[0].priority, 2);
        p.cycle_selected_priority();
        assert_eq!(p.tasks[0].priority, 0);
        p.remove_selected();
        assert!(p.tasks.is_empty());
    }

    #[test]
    fn layout_and_hits_are_consistent() {
        let p = temp_panel();
        let l = layout_for(Rect::new(0.0, 0.0, 1600.0, 900.0), 1.0);
        assert!(l.panel.contains(l.input.x, l.input.y));
        assert_eq!(hit(&p, &l, l.close.x + 2.0, l.close.y + 2.0), TasksHit::Close);
        assert_eq!(hit(&p, &l, l.input.x + 2.0, l.input.y + 2.0), TasksHit::Input);
        assert_eq!(hit(&p, &l, 1.0, 1.0), TasksHit::Outside);
    }
}
