//! Retain the same tab geometry for rendering and pointer input.
use super::tab::TabManager;
use unicode_width::UnicodeWidthStr;

/// A click selects immediately. Only a horizontal drag to another visible
/// slot can move the tab. Never reuse an index after a tab was closed.
pub struct TabDrag {
    owner: super::PaneId,
    count: usize,
    source: usize,
    start: f32,
    pub target: Option<usize>,
}

impl TabDrag {
    pub fn new(tabs: &TabManager, x: f32) -> Self {
        Self {
            owner: tabs.active_pane_id(), count: tabs.tab_count(),
            source: tabs.active_tab, start: x, target: None,
        }
    }

    pub fn valid(&self, tabs: &TabManager) -> bool {
        self.owner == tabs.active_pane_id() && self.count == tabs.tab_count()
            && self.source == tabs.active_tab
    }

    pub fn motion(&mut self, bar: &TabBar, x: f32, over_bar: bool) -> bool {
        let target = if over_bar && (x - self.start).abs() >= 5. {
            bar.hit(x).filter(|&idx| idx != self.source)
        } else {
            None
        };
        let changed = self.target != target;
        self.target = target;
        changed
    }
}

#[derive(Default)]
pub struct TabBar {
    pub items: Vec<(String, bool, f32, f32)>,
    first: usize,
    titles: Vec<String>,
    pub bells: Vec<bool>,
    layout: Option<(usize, usize, u32, f32)>,
}

impl TabBar {
    pub fn slot(&self, index: usize) -> Option<usize> {
        index.checked_sub(self.first).filter(|&i| i < self.items.len())
    }

    pub fn hit(&self, x: f32) -> Option<usize> {
        self.items.iter().position(|(_, _, l, r)| *l <= x && x < *r)
            .map(|slot| self.first + slot)
    }

    /// Return true only for changes to visible labels, bells or geometry.
    pub fn update(&mut self, tabs: &TabManager, width: u32, cell: f32) -> bool {
        let count = tabs.tab_count();
        if count < 2 {
            if self.items.is_empty() { return false; }
            *self = Self::default();
            return true;
        }
        // Leave room for the tab number and two margins.
        let span = width as f32 + 1.;
        let min_width = (count.ilog10() + 3) as f32 * cell;
        let visible = ((span / (min_width + 1.)) as usize).clamp(1, count);
        // Even the shortest natural label has "1:" and four padding cells.
        // If those cannot fit, hidden titles cannot affect any visible slot.
        let overflow = (6. * cell + 1.) * count as f32 > span;
        let (first, shown) = if overflow {
            // Keep neighboring tabs under the pointer until focus crosses an edge.
            let earliest = (tabs.active_tab + 1).saturating_sub(visible);
            let latest = tabs.active_tab.min(count - visible);
            (self.first.clamp(earliest, latest), visible)
        } else {
            (0, count)
        };
        let key = (tabs.active_tab, count, width, cell);
        let mut changed = self.layout != Some(key);
        self.bells.resize(shown, false);
        let mut bell_changed = false;
        for (cached, tab) in self.bells.iter_mut().zip(&tabs.tabs[first..first + shown]) {
            bell_changed |= *cached != tab.bell;
            *cached = tab.bell;
        }
        self.titles.resize_with(shown, String::new);
        for (cached, tab) in self.titles.iter_mut().zip(&tabs.tabs[first..first + shown]) {
            let title = tab.name.as_deref().or(tab.active_pane().terminal.grid.window_title.as_deref()).unwrap_or_default();
            if cached != title {
                title.clone_into(cached);
                changed = true;
            }
        }
        if !changed { return bell_changed; }
        self.layout = Some(key);

        let mut x = 0.;
        let mut items: Vec<_> = self.titles.iter().enumerate().map(|(i, title)| {
            let n = first + i + 1;
            let label = if title.is_empty() { format!("{n}:Tab {n}") } else { format!("{n}:{title}") };
            let cols = label.width();
            let start = x;
            let end = x + ((cols + 4) as f32 * cell).min((20. * cell).max(200.));
            x = end + 1.;
            (label, first + i == tabs.active_tab, start, end)
        }).collect();

        if overflow || x - 1. > width as f32 {
            // Round absolute edges to avoid accumulating fractional pixels.
            let edge = |i: usize| (span * i as f32 / shown as f32).round();
            for (slot, (_, _, start, end)) in items.iter_mut().enumerate() {
                *start = edge(slot);
                *end = edge(slot + 1) - 1.;
            }
        }
        for (label, _, start, end) in &mut items {
            let cols = (((*end - *start) / cell) as usize).saturating_sub(2);
            // When even the prefix barely fits, keep the tab number.
            let digits = label.find(':').unwrap_or(0);
            if cols <= digits + 1 {
                label.truncate(cols.min(digits));
            } else {
                crate::ellipsize(label, cols);
            }
        }
        self.first = first;
        if items == self.items { return bell_changed; }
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
        let mut tabs = TabManager::new(Terminal::for_test(40, 12), area);
        for _ in 1..n {
            tabs.new_tab(Terminal::for_test(40, 12), area);
        }
        for tab in &mut tabs.tabs {
            tab.active_pane_mut().terminal.grid.window_title = Some(title.into());
        }
        tabs
    }

    #[test]
    fn background_bell_marks_once_and_follows_a_reordered_tab() {
        let mut tabs = tabs(2, "shell");
        let mut bar = TabBar::default();
        assert!(bar.update(&tabs, 800, 10.));
        for first in [true, false] {
            tabs.tabs[0].active_pane_mut().terminal.grid.bell_triggered = true;
            assert!(!tabs.take_visual_bell(true));
            assert_eq!(bar.update(&tabs, 800, 10.), first);
            assert_eq!(bar.bells, [true, false]);
        }
        assert!(tabs.move_active_tab(0));
        assert!(!tabs.take_visual_bell(true));
        assert!(bar.update(&tabs, 800, 10.));
        assert_eq!(bar.bells, [false, true]);
        assert!(tabs.select_tab(1));
        assert!(!tabs.take_visual_bell(true));
        assert!(bar.update(&tabs, 800, 10.));
        assert_eq!(bar.bells, [false, false]);
        tabs.active_terminal_mut().grid.bell_triggered = true;
        assert!(tabs.take_visual_bell(true));
        tabs.tabs[0].active_pane_mut().terminal.grid.bell_triggered = true;
        assert!(!tabs.take_visual_bell(false));
        assert!(!tabs.take_visual_bell(true));
        assert!(!bar.update(&tabs, 800, 10.));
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
        assert_eq!(bar.items[0].0, "1:日本語の…");
        tabs.active_terminal_mut().grid.window_title = Some("日本語の端末の二".into());
        assert!(!bar.update(&tabs, 1024, 10.));
        assert!(bar.update(&tabs, 1920, 10.));
        assert!(bar.items.last().unwrap().0.ends_with('二'));
    }

    #[test]
    fn dragging_uses_visible_slots_and_rejects_stale_or_outside_drops() {
        let mut bar = TabBar::default();
        let mut tabs = tabs(10, "terminal");
        bar.update(&tabs, 81, 10.);
        let mut drag = TabDrag::new(&tabs, 61.);
        assert!(drag.motion(&bar, 10., true));
        assert_eq!(drag.target, Some(8));
        assert_eq!(bar.slot(8), Some(0));
        assert_eq!(bar.slot(0), None);
        assert!(drag.motion(&bar, 10., false));
        assert_eq!(drag.target, None);
        assert!(!drag.motion(&bar, 62., true));
        assert!(drag.valid(&tabs));
        tabs.close_active_tab();
        assert!(!drag.valid(&tabs));
    }

    #[test]
    fn overflow_scrolls_only_far_enough_to_reveal_focus() {
        let mut bar = TabBar::default();
        let mut tabs = tabs(10, "terminal");
        for (active, first) in [(0, 0), (2, 0), (3, 1), (2, 1), (0, 0), (9, 7), (6, 6)] {
            tabs.select_tab(active);
            bar.update(&tabs, 122, 10.);
            assert_eq!(bar.hit(0.), Some(first));
            assert_eq!(bar.hit(121.), Some(first + 2));
            assert_eq!(bar.slot(active), Some(active - first));
        }
        bar.update(&tabs, 204, 10.);
        assert_eq!(bar.hit(0.), Some(5));
        tabs.close_active_tab();
        bar.update(&tabs, 204, 10.);
        assert_eq!(bar.hit(203.), Some(8));
    }

    #[test]
    fn a_name_replaces_the_window_title_until_it_is_cleared() {
        let mut tabs = tabs(2, "shell");
        let mut bar = TabBar::default();
        bar.update(&tabs, 1920, 10.);
        assert_eq!(bar.items[0].0, "1:shell");
        for (name, label) in [(" 作業用 ", "1:作業用"), ("", "1:shell")] {
            tabs.tabs[0].active_pane_mut().terminal.tab_name = Some(name.into());
            tabs.take_names();
            assert!(bar.update(&tabs, 1920, 10.));
            assert_eq!(bar.items[0].0, label);
            assert_eq!(bar.items[1].0, "2:shell");
        }
    }

    #[test]
    fn overflow_does_not_cache_hidden_titles_until_revealed() {
        let mut bar = TabBar::default();
        let mut tabs = tabs(10, "terminal");
        bar.update(&tabs, 122, 10.);
        tabs.tabs[0].active_pane_mut().terminal.grid.window_title = Some("updated".into());
        assert!(!bar.update(&tabs, 122, 10.));
        assert_eq!(bar.titles.len(), 3);
        tabs.select_tab(0);
        assert!(bar.update(&tabs, 122, 10.));
        assert_eq!(bar.titles[0], "updated");
        assert!(bar.update(&tabs, 1600, 10.));
        assert_eq!(bar.items[0].0, "1:updated");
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
