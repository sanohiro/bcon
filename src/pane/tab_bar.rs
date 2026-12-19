//! Retain the same tab geometry for rendering and pointer input.
use super::tab::TabManager;
use unicode_width::UnicodeWidthChar;

#[derive(Default)]
pub struct TabBar {
    pub items: Vec<(String, bool, f32, f32)>,
    first: usize,
    titles: Vec<String>,
    layout: Option<(usize, u32, f32)>,
}

impl TabBar {
    pub fn hit(&self, x: f32) -> Option<usize> {
        self.items.iter().position(|(_, _, l, r)| *l <= x && x < *r)
            .map(|slot| self.first + slot)
    }

    /// Return true only for changes to visible labels or geometry.
    pub fn update(&mut self, tabs: &TabManager, width: u32, cell: f32) -> bool {
        let count = tabs.tab_count();
        if count < 2 {
            if self.items.is_empty() { return false; }
            *self = Self::default();
            return true;
        }
        let key = (tabs.active_tab, width, cell);
        let mut changed = self.layout != Some(key) || self.titles.len() != count;
        self.titles.resize_with(count, String::new);
        for (cached, tab) in self.titles.iter_mut().zip(&tabs.tabs) {
            let title = tab.active_pane().terminal.grid.window_title.as_deref().unwrap_or_default();
            if cached != title {
                title.clone_into(cached);
                changed = true;
            }
        }
        if !changed { return false; }
        self.layout = Some(key);

        let mut x = 0.;
        let mut items: Vec<_> = self.titles.iter().enumerate().map(|(i, title)| {
            let n = i + 1;
            let label = if title.is_empty() { format!("{n}:Tab {n}") } else { format!("{n}:{title}") };
            let cols: usize = label.chars().map(|c| c.width().unwrap_or(0)).sum();
            let start = x;
            let end = x + ((cols + 4) as f32 * cell).min(200.);
            x = end + 1.;
            (label, i == tabs.active_tab, start, end)
        }).collect();

        let mut first = 0;
        if x - 1. > width as f32 {
            // Leave room for the tab number and two margins. Keep the active
            // tab on screen even when the numbers alone would overflow.
            let span = width as f32 + 1.;
            let min_width = (count.ilog10() + 3) as f32 * cell;
            let visible = ((span / (min_width + 1.)) as usize).clamp(1, count);
            first = (tabs.active_tab / visible * visible).min(count - visible);
            items.drain(..first);
            items.truncate(visible);
            // Round absolute edges to avoid accumulating fractional pixels.
            let edge = |i: usize| (span * i as f32 / visible as f32).round();
            for (slot, (_, _, start, end)) in items.iter_mut().enumerate() {
                *start = edge(slot);
                *end = edge(slot + 1) - 1.;
            }
        }
        for (label, _, start, end) in &mut items {
            let mut remaining = (((*end - *start) / cell) as usize).saturating_sub(2);
            for (offset, ch) in label.char_indices() {
                let Some(rest) = remaining.checked_sub(ch.width().unwrap_or(0)) else {
                    label.truncate(offset);
                    break;
                };
                remaining = rest;
            }
        }
        self.first = first;
        if items == self.items { return false; }
        self.items = items;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pane::PaneRect, terminal::Terminal};

    fn tabs(n: usize, title: &str) -> TabManager {
        let area = PaneRect::new(0., 0., 800., 480.);
        let mut tabs = TabManager::new(Terminal::new(40, 12).unwrap(), area);
        for _ in 1..n {
            tabs.new_tab(Terminal::new(40, 12).unwrap(), area);
        }
        for tab in &mut tabs.tabs {
            tab.active_pane_mut().terminal.grid.window_title = Some(title.into());
        }
        tabs
    }

    #[test]
    fn wide_titles_use_display_cells_for_layout_and_hits() {
        let mut bar = TabBar::default();
        let tabs = tabs(2, "日本語の端末");
        assert!(bar.update(&tabs, 800, 10.));
        assert_eq!(bar.items[0].0, "1:日本語の端末");
        assert_eq!(bar.hit(179.), Some(0));
        assert_eq!(bar.hit(180.), None);
        assert_eq!(bar.hit(181.), Some(1));
        assert!(!bar.update(&tabs, 800, 10.));
    }

    #[test]
    fn clipped_changes_do_not_damage_the_bar() {
        let mut bar = TabBar::default();
        let mut tabs = tabs(7, "日本語の端末の一");
        assert!(bar.update(&tabs, 1024, 10.));
        assert_eq!(bar.hit(1023.), Some(6));
        assert_eq!(bar.hit(1024.), None);
        assert_eq!(bar.items[0].0, "1:日本語の端");
        tabs.active_terminal_mut().grid.window_title = Some("日本語の端末の二".into());
        assert!(!bar.update(&tabs, 1024, 10.));
        assert!(bar.update(&tabs, 1920, 10.));
        assert!(bar.items.last().unwrap().0.ends_with('二'));
    }

    #[test]
    fn tiny_view_keeps_the_active_number_and_original_index() {
        let mut bar = TabBar::default();
        let mut tabs = tabs(10, "");
        assert!(bar.update(&tabs, 81, 10.));
        assert_eq!(bar.hit(80.), Some(9));
        assert_eq!(bar.items[1].0, "10");
        tabs.select_tab(0);
        assert!(bar.update(&tabs, 81, 10.));
        assert_eq!(bar.hit(0.), Some(0));
        assert!(bar.update(&self::tabs(1, ""), 81, 10.));
        assert!(bar.hit(0.).is_none());
    }
}
