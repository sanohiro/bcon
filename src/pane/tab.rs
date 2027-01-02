//! Tab and TabManager: manage multiple tabs, each containing a pane tree

use std::collections::HashMap;

use super::layout;
use super::split_tree::SplitTree;
use super::{Direction, NavDirection, Pane, PaneId, PaneRect};
use crate::terminal::Terminal;

/// A single tab containing a split tree and its panes
pub struct Tab {
    tree: SplitTree,
    pub layout: layout::Layout,
    pub panes: HashMap<PaneId, Pane>,
    pub active_pane: PaneId,
    last_left: u64,
    focus_serial: u64,
    pub zoomed_pane: Option<PaneId>,
    pub(crate) bell: bool,
    /// Name given by the user, shown instead of the window title
    pub name: Option<String>,
}

impl Tab {
    /// Redraw every pane in full.
    pub fn mark_all_dirty(&mut self) {
        for pane in self.panes.values_mut() { pane.terminal.mark_all_dirty(); }
    }

    /// Create a new tab with a single pane
    pub fn new(pane_id: PaneId, terminal: Terminal, rect: PaneRect) -> Self {
        let tree = SplitTree::new(pane_id);
        let mut panes = HashMap::new();
        panes.insert(pane_id, Pane::new(pane_id, terminal, rect));
        Self {
            tree,
            layout: layout::Layout { tiles: vec![(pane_id, rect)], dividers: Vec::new() },
            panes,
            active_pane: pane_id,
            last_left: 0,
            focus_serial: 0,
            zoomed_pane: None,
            bell: false,
            name: None,
        }
    }

    /// Focus history follows pane identities through swaps and relayouts.
    pub fn focus(&mut self, id: PaneId) {
        if self.active_pane == id { return; }
        self.focus_serial += 1;
        self.active_pane = id;
        self.active_pane_mut().last_focus = self.focus_serial;
    }

    /// Get a reference to the active pane
    pub fn active_pane(&self) -> &Pane {
        self.panes.get(&self.active_pane).expect("active pane must exist")
    }

    /// Get a mutable reference to the active pane
    pub fn active_pane_mut(&mut self) -> &mut Pane {
        self.panes
            .get_mut(&self.active_pane)
            .expect("active pane must exist")
    }

    /// Recalculate layout for all panes in this tab
    pub fn relayout(&mut self, available: PaneRect) {
        self.layout.update(&self.tree, available);
        self.apply_layout(available);
    }

    fn apply_layout(&mut self, available: PaneRect) {
        for &(id, rect) in &self.layout.tiles {
            let pane = self.panes.get_mut(&id).expect("every tile has a pane");
            pane.rect = if self.zoomed_pane == Some(id) { available } else { rect };
        }
    }

    /// Split the active pane
    pub fn split(
        &mut self,
        new_pane_id: PaneId,
        terminal: Terminal,
        direction: Direction,
        available: PaneRect,
    ) {
        self.tree
            .split(self.active_pane, new_pane_id, direction, 0.5);

        // Add new pane with a temporary rect (will be set by relayout)
        let pane = Pane::new(new_pane_id, terminal, PaneRect::new(0.0, 0.0, 0.0, 0.0));
        self.panes.insert(new_pane_id, pane);

        self.zoomed_pane = None;
        // Focus the new pane
        self.focus(new_pane_id);

        // Recalculate all rects
        self.relayout(available);
    }

    /// Close the active pane. Returns None if it was the last pane.
    pub fn close_active_pane(&mut self, available: PaneRect) -> Option<PaneId> {
        self.close_pane(self.active_pane, available)
    }

    fn close_pane(&mut self, closing: PaneId, available: PaneRect) -> Option<PaneId> {
        self.take_pane(closing, available).map(|(_, focus)| focus)
    }

    fn take_pane(&mut self, closing: PaneId, available: PaneRect) -> Option<(Pane, PaneId)> {
        let new_focus = self.tree.remove(closing, |id| self.panes[&id].last_focus)?;
        let pane = self.panes.remove(&closing).expect("tree leaf must have a pane");
        if self.active_pane == closing {
            self.focus(new_focus);
        }

        // A hidden pane may exit while the survivor is zoomed.
        if self.zoomed_pane == Some(closing) || self.panes.len() == 1 {
            self.zoomed_pane = None;
        }

        self.relayout(available);
        Some((pane, new_focus))
    }

    fn neighbor(&self, direction: NavDirection) -> Option<PaneId> {
        self.layout.navigate(self.active_pane, direction, |id| self.panes[&id].last_focus)
    }

    /// Keep focus and terminal state with the pane that moves.
    pub fn swap_active(&mut self, direction: NavDirection, available: PaneRect) -> bool {
        if self.zoomed_pane.is_some() { return false; }
        let Some(target) = self.neighbor(direction) else { return false };
        if !self.tree.swap_leaves(self.active_pane, target) { return false; }
        self.relayout(available);
        true
    }

    /// Navigate to an adjacent pane
    pub fn navigate(&mut self, direction: NavDirection, available: PaneRect) -> bool {
        self.focus_target(self.neighbor(direction), available)
    }

    pub fn toggle_last_pane(&mut self, available: PaneRect) -> bool {
        let previous = self.panes.values()
            .filter(|pane| pane.id != self.active_pane)
            .max_by_key(|pane| pane.last_focus)
            .map(|pane| pane.id);
        self.focus_target(previous, available)
    }

    fn focus_target(&mut self, target: Option<PaneId>, available: PaneRect) -> bool {
        if let Some(target) = target {
            self.focus(target);
            if self.zoomed_pane.is_some() {
                self.zoomed_pane = Some(target);
                self.relayout(available);
            }
            true
        } else {
            false
        }
    }

    /// Whether splitting the active pane leaves both halves at least
    /// `min_w` x `min_h` pixels.
    pub fn split_rect(&self, direction: Direction, min_w: f32, min_h: f32) -> Option<PaneRect> {
        let (first, second) = layout::split_rect(self.layout.tile(self.active_pane)?, direction, 0.5);
        (first.width.min(second.width) >= min_w && first.height.min(second.height) >= min_h)
            .then_some(second)
    }

    pub fn split_rect_in(&self, direction: Direction, area: PaneRect, min_w: f32, min_h: f32) -> Option<PaneRect> {
        let mut next = layout::Layout::default();
        next.update(&self.tree, area);
        let (first, second) = layout::split_rect(next.tile(self.active_pane)?, direction, 0.5);
        (first.width.min(second.width) >= min_w && first.height.min(second.height) >= min_h)
            .then_some(second)
    }

    /// Resize the active pane's split ratio in the given direction. A resize
    /// that would shrink any pane below `min_w` x `min_h` pixels is refused.
    pub fn resize_active(
        &mut self,
        delta: f32,
        direction: super::Direction,
        available: PaneRect,
        min_w: f32,
        min_h: f32,
    ) -> bool {
        if self.zoomed_pane.is_some() { return false; }
        let mut tree = self.tree.clone();
        if !tree.resize_ratio(self.active_pane, delta, direction) { return false; }
        self.apply_resize(tree, available, min_w, min_h)
    }

    pub fn toggle_split_orientation(&mut self, available: PaneRect, cell_w: f32, cell_h: f32) -> bool {
        if self.zoomed_pane.is_some() { return false; }
        let mut tree = self.tree.clone();
        if !tree.toggle_orientation(self.active_pane) { return false; }
        self.apply_resize(tree, available, cell_w, cell_h)
    }

    pub fn equalize(&mut self, available: PaneRect, cell_w: f32, cell_h: f32) -> bool {
        if self.zoomed_pane.is_some() { return false; }
        let mut tree = self.tree.clone();
        tree.equalize();
        self.apply_resize(tree, available, cell_w, cell_h)
    }

    pub fn grab_divider(&self, x: f32, y: f32, cell_w: f32, cell_h: f32) -> Option<layout::DividerDrag> {
        if self.zoomed_pane.is_some() { return None; }
        self.layout.grab(&self.tree, x, y, cell_w, cell_h)
    }

    pub fn resize_divider(&mut self, drag: layout::DividerDrag, available: PaneRect, min_w: f32, min_h: f32) -> bool {
        if self.zoomed_pane.is_some() || !drag.valid(&self.layout) { return false; }
        let mut tree = self.tree.clone();
        if !drag.apply(&mut tree) { return false; }
        self.apply_resize(tree, available, min_w, min_h)
    }

    fn apply_resize(&mut self, tree: SplitTree, available: PaneRect, min_w: f32, min_h: f32) -> bool {
        let mut next = layout::Layout::default();
        next.update(&tree, available);
        if next.tiles == self.layout.tiles { return false; }
        // A ratio change preserves tree order. Check every descendant before
        // publishing either the new rectangles or the dividers.
        for ((_, old), (_, new)) in self.layout.tiles.iter().zip(&next.tiles) {
            if (new.width < min_w && new.width < old.width)
                || (new.height < min_h && new.height < old.height)
            {
                return false;
            }
        }
        self.tree = tree;
        self.layout = next;
        self.apply_layout(available);
        true
    }

    /// Toggle zoom for the active pane
    pub fn toggle_zoom(&mut self) -> bool {
        if self.zoomed_pane.is_some() {
            self.zoomed_pane = None;
        } else if self.panes.len() > 1 {
            self.zoomed_pane = Some(self.active_pane);
        } else {
            return false;
        }
        true
    }

    /// Find which pane contains the given pixel coordinate
    pub fn pane_at(&self, px: f32, py: f32) -> Option<PaneId> {
        for (id, pane) in &self.panes {
            if pane.rect.contains(px, py) {
                return Some(*id);
            }
        }
        None
    }

    /// Number of panes
    pub fn pane_count(&self) -> usize {
        self.panes.len()
    }
}

#[derive(Default)]
pub struct ReapResult {
    pub changed: bool,
    pub failed: bool,
}

/// Manages multiple tabs
pub struct TabManager {
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    tab_serial: u64,
    next_pane_id: u32,
    pty_peers: Vec<(usize, PaneId)>,
    next_pty_peer: usize,
}

fn same_login(source: Option<u32>, mut others: impl Iterator<Item = Option<u32>>) -> bool {
    source.is_some() && others.all(|uid| uid == source)
}

impl TabManager {
    /// Create a TabManager with a single tab containing one pane
    pub fn new(terminal: Terminal, rect: PaneRect) -> Self {
        let pane_id = PaneId(0);
        let tab = Tab::new(pane_id, terminal, rect);
        Self {
            tabs: vec![tab],
            active_tab: 0,
            tab_serial: 0,
            next_pane_id: 1,
            pty_peers: Vec::new(),
            next_pty_peer: 0,
        }
    }

    /// Allocate a new unique PaneId
    pub fn next_pane_id(&mut self) -> PaneId {
        loop {
            let id = PaneId(self.next_pane_id);
            self.next_pane_id = self.next_pane_id.wrapping_add(1);
            if !self.tabs.iter().any(|tab| tab.panes.contains_key(&id)) {
                return id;
            }
        }
    }

    /// A visible tab flashes immediately. Other tabs keep a single mark until selected.
    pub fn take_visual_bell(&mut self, enabled: bool) -> bool {
        let mut flash = false;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let mut rang = false;
            for pane in tab.panes.values_mut() {
                rang |= std::mem::take(&mut pane.terminal.grid.bell_triggered);
            }
            if index == self.active_tab {
                flash = enabled && rang;
                tab.bell = false;
            } else {
                tab.bell = enabled && (tab.bell || rang);
            }
        }
        flash
    }

    /// Get the active tab
    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active_tab]
    }

    /// Get the active tab mutably
    pub fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active_tab]
    }

    /// Get a mutable reference to the active pane's terminal
    pub fn active_terminal_mut(&mut self) -> &mut Terminal {
        &mut self.active_tab_mut().active_pane_mut().terminal
    }

    /// Get a reference to the active pane's terminal
    pub fn active_terminal(&self) -> &Terminal {
        &self.active_tab().active_pane().terminal
    }

    /// Split the active pane in the active tab
    pub fn split(
        &mut self,
        direction: Direction,
        terminal: Terminal,
        available: PaneRect,
    ) -> PaneId {
        let new_id = self.next_pane_id();
        self.active_tab_mut().split(new_id, terminal, direction, available);
        new_id
    }

    /// A real tab switch invalidates the retained frame. A single-tab
    /// swipe or repeated selection must leave its damage state alone.
    pub fn select_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() || index == self.active_tab { return false; }
        self.tab_serial += 1;
        self.tabs[self.active_tab].last_left = self.tab_serial;
        self.active_tab = index;
        for pane in self.active_tab_mut().panes.values_mut() {
            pane.terminal.mark_all_dirty();
        }
        true
    }

    /// Keep the terminal, including its PTY, and its pane ID. Focus history
    /// within each tab uses a separate serial, so start a new one here.
    pub fn detach_pane(&mut self, area: PaneRect, cell_w: f32, cell_h: f32) -> bool {
        let id = self.active_pane_id();
        let Some((pane, _)) = self.active_tab_mut().take_pane(id, area) else { return false };
        Self::resize_tab_terminals(self.active_tab_mut(), cell_w, cell_h);
        let index = self.active_tab + 1;
        self.tabs.insert(index, Tab::new(id, pane.terminal, area));
        self.select_tab(index);
        self.resize_terminals_to_rects(cell_w, cell_h);
        true
    }

    /// Insert a single-pane tab beside the focused pane of its left neighbor.
    /// Check size and login ownership before removing anything from the source.
    pub fn join_tab(&mut self, direction: Direction, area: PaneRect, cell_w: f32, cell_h: f32, service: bool) -> bool {
        let Some(target) = self.active_tab.checked_sub(1) else { return false };
        let dest = &self.tabs[target];
        if self.active_tab().pane_count() != 1 || dest.split_rect_in(direction, area, cell_w, cell_h).is_none() {
            return false;
        }
        if service && !same_login(self.active_terminal().logged_in_uid(),
            dest.panes.values().map(|p| p.terminal.logged_in_uid())) {
            return false;
        }

        let source = self.active_tab;
        self.select_tab(target);
        let pane = self.tabs.remove(source).panes.into_values().next().expect("single pane");
        self.active_tab_mut().split(pane.id, pane.terminal, direction, area);
        self.resize_terminals_to_rects(cell_w, cell_h);
        self.active_terminal_mut().mark_all_dirty();
        true
    }

    /// Move the entire tab without changing focus history or terminal damage.
    pub fn move_active_tab(&mut self, target: usize) -> bool {
        if target >= self.tabs.len() || target == self.active_tab { return false; }
        let tab = self.tabs.remove(self.active_tab);
        self.tabs.insert(target, tab);
        self.active_tab = target;
        true
    }

    /// Store names entered since the last call. An empty one restores the title.
    pub fn take_names(&mut self) {
        for tab in &mut self.tabs {
            if let Some(name) = tab.panes.values_mut().find_map(|pane| pane.terminal.tab_name.take()) {
                let name = name.trim();
                tab.name = (!name.is_empty()).then(|| name.to_string());
            }
        }
    }

    pub fn toggle_last_tab(&mut self) -> bool {
        // This shortcut targets a specific tab. Never substitute an older
        // tab if the immediate predecessor has already closed.
        if self.tab_serial == 0 { return false; }
        let Some(last) = self.tabs.iter().position(|tab| tab.last_left == self.tab_serial) else { return false };
        self.select_tab(last)
    }

    fn remove_tab(&mut self, index: usize) {
        self.tabs.remove(index);
        if index == self.active_tab {
            // Selection order belongs to each surviving tab, independent of
            // strip indices and the order in which finished PTYs are reaped.
            self.active_tab = self.tabs.iter().enumerate()
                .max_by_key(|(_, tab)| tab.last_left)
                .map_or(0, |(i, _)| i);
        } else if index < self.active_tab {
            self.active_tab -= 1;
        }
    }

    /// Close the active pane. Returns false if it was the last pane in the last tab.
    pub fn close_active_pane(&mut self, available: PaneRect) -> bool {
        let tab = &mut self.tabs[self.active_tab];
        if tab.pane_count() > 1 {
            tab.close_active_pane(available);
            true
        } else if self.tabs.len() > 1 {
            // Close the whole tab
            self.remove_tab(self.active_tab);
            true
        } else {
            false // Last pane in last tab
        }
    }

    /// The next login reuses this manager. Leave no index into closed tabs.
    pub fn close_all(&mut self) {
        self.tabs.clear();
        self.active_tab = 0;
    }

    /// Add a new tab with a single pane
    pub fn new_tab(&mut self, terminal: Terminal, rect: PaneRect) -> PaneId {
        let pane_id = self.next_pane_id();
        let tab = Tab::new(pane_id, terminal, rect);
        self.tabs.push(tab);
        self.select_tab(self.tabs.len() - 1);
        pane_id
    }

    /// Close the active tab. Returns false if it's the last tab.
    pub fn close_active_tab(&mut self) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        self.remove_tab(self.active_tab);
        true
    }

    /// A service console must never combine histories across login users.
    fn notification_visible(active: &Terminal, pane: &Terminal, service: bool) -> bool {
        !service || std::ptr::eq(active, pane)
            || active.logged_in_uid().is_some_and(|uid| pane.logged_in_uid() == Some(uid))
    }

    pub fn notification_rows(&self, service: bool) -> Vec<(PaneId, &crate::terminal::Notification)> {
        let mut rows = Vec::new();
        for pane in self.tabs.iter().flat_map(|tab| tab.panes.values()) {
            if !pane.terminal.notifications.is_empty()
                && Self::notification_visible(self.active_terminal(), &pane.terminal, service)
            {
                rows.extend(pane.terminal.notifications.iter().map(|n| (pane.id, n)));
            }
        }
        rows.sort_by_key(|(_, n)| std::cmp::Reverse(n.timestamp));
        rows
    }

    pub fn clear_notifications(&mut self, service: bool) {
        let active_tab = self.active_tab;
        let active_pane = self.active_tab().active_pane;
        let active_uid = self.active_terminal().logged_in_uid();
        for (tab_idx, tab) in self.tabs.iter_mut().enumerate() {
            for pane in tab.panes.values_mut() {
                let visible = !service
                    || (tab_idx == active_tab && pane.id == active_pane)
                    || active_uid.is_some_and(|uid| pane.terminal.logged_in_uid() == Some(uid));
                if visible {
                    pane.terminal.notifications.clear();
                    pane.terminal.last_notification_seq = pane.terminal.notification_seq;
                }
            }
        }
    }

    /// Resolve the displayed notification again in case the pane closed,
    /// its history expired, or its login changed while the panel was open.
    pub fn visit_notification(&mut self, key: (PaneId, std::time::Instant), service: bool,
                              available: PaneRect) -> bool {
        let (id, timestamp) = key;
        let Some(index) = self.tabs.iter().position(|tab| tab.panes.get(&id).is_some_and(|p| {
            Self::notification_visible(self.active_terminal(), &p.terminal, service)
                && p.terminal.notifications.iter().any(|n| n.timestamp == timestamp)
        })) else { return false };
        self.select_tab(index);
        let tab = self.active_tab_mut();
        tab.focus(id);
        if tab.zoomed_pane.is_some() { tab.zoomed_pane = Some(id); }
        tab.relayout(available);
        for pane in tab.panes.values_mut() { pane.terminal.mark_all_dirty(); }
        true
    }

    /// Switch to next tab
    pub fn next_tab(&mut self, wrap: bool) -> bool {
        let next = self.active_tab + 1;
        self.select_tab(if wrap && next == self.tabs.len() { 0 } else { next })
    }

    /// Switch to previous tab
    pub fn prev_tab(&mut self, wrap: bool) -> bool {
        self.select_tab(if wrap && self.active_tab == 0 {
            self.tabs.len().saturating_sub(1)
        } else {
            self.active_tab.saturating_sub(1)
        })
    }

    /// A completed synchronized frame must survive until it is submitted, even
    /// when the previous DRM flip is still pending.
    pub fn awaiting_present(&self, index: usize, pane: &Pane) -> bool {
        let tab = &self.tabs[index];
        index == self.active_tab && (tab.zoomed_pane.is_none() || pane.id == tab.active_pane)
            && pane.terminal.grid.frame_complete
    }

    pub fn update_visibility(&mut self, displayed: bool) {
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            for (&id, pane) in &mut tab.panes {
                pane.terminal.set_visible(displayed && index == self.active_tab
                    && tab.zoomed_pane.is_none_or(|zoom| zoom == id));
            }
        }
    }

    /// Read the focused PTY first, then rotate through peers within the frame budget.
    pub fn process_all_pty(&mut self, preserve_frames: bool, baseline: u32) -> (bool, bool) {
        use std::time::{Duration, Instant};
        const QUANTUM: usize = 4096;
        // Return to the input loop between long PTY bursts, even with
        // continuous image traffic. A single decoder call can exceed this.
        let deadline = Instant::now() + Duration::from_millis(1);
        let active_tab = self.active_tab;
        let Some(tab) = self.tabs.get(active_tab) else {
            return (false, false);
        };
        let focused = tab.active_pane;
        let zoomed = tab.zoomed_pane.is_some();
        let mut visible_output = false;
        self.pty_peers.clear();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            for (&id, pane) in &mut tab.panes {
                pane.terminal.flush_input();
                if let Some(transfer) = &mut pane.terminal.kitty_decoder {
                    transfer.expire(Instant::now());
                }
                if pane.terminal.grid.expire_synchronized_update()
                    && index == active_tab
                    && (!zoomed || id == focused)
                {
                    visible_output = true;
                }
                if id != focused {
                    self.pty_peers.push((index, id));
                }
            }
        }
        let read = |pane: &mut Pane, visible: bool| {
            if visible && preserve_frames && pane.terminal.grid.frame_complete {
                return true;
            }
            pane.terminal.grid.cell_baseline = baseline;
            pane.terminal.grid.output_changed = false;
            // Large images arrive as hundreds of short chunks. Keep draining
            // until the deadline, checking for synchronized updates after
            // every quantum. A queued peer still gets its turn below.
            let limit = if pane.terminal.kitty_decoder.is_some() {
                8 * crate::terminal::READ_BUF_SIZE
            } else {
                crate::terminal::READ_BUF_SIZE
            };
            let mut total = 0;
            let mut retried = false;
            while total < limit {
                // A video frame can contain hundreds of APCs. Drain queued
                // chunks in a single read while still stopping at sync boundaries.
                let bytes = if pane.terminal.kitty_decoder.is_some() {
                    crate::terminal::READ_BUF_SIZE
                } else {
                    QUANTUM
                };
                match pane.terminal.process_pty_output(bytes.min(limit - total)) {
                    Ok(0) if !retried && total > 0 && pane.terminal.kitty_decoder.is_some()
                        && Instant::now() < deadline => {
                        // A producer can briefly drain its queue between APCs.
                        // Yield once per gap before polling the entire seat.
                        std::thread::yield_now();
                        retried = true;
                    }
                    Ok(0) => break,
                    Ok(n) => {
                        retried = false;
                        total += n;
                    }
                    Err(e) => {
                        log::warn!("PTY read error for pane {:?}: {}", pane.id, e);
                        break;
                    }
                }
                if pane.terminal.grid.frame_complete || Instant::now() >= deadline {
                    break;
                }
            }
            if total > 0 && pane.id == focused {
                crate::latency::focused_bytes(total);
            }
            pane.terminal.grid.output_changed
        };
        let pane = self.tabs[active_tab].active_pane_mut();
        let focused_changed = read(pane, true);
        visible_output |= focused_changed && !pane.terminal.is_synchronized_update();

        // One peer always gets a turn, even when parsing the focused pane took the entire budget.
        let count = self.pty_peers.len();
        for _ in 0..count {
            self.next_pty_peer %= count;
            let (index, id) = self.pty_peers[self.next_pty_peer];
            self.next_pty_peer += 1;
            let pane = self.tabs[index].panes.get_mut(&id).unwrap();
            let visible = index == active_tab && !zoomed;
            let changed = read(pane, visible);
            // As for the focused pane (main loop): output can move the text
            // under a viewport-relative selection. No drag is in progress here.
            if changed && pane.terminal.scroll_offset == 0 {
                pane.terminal.clear_selection();
            }
            visible_output |= changed
                && visible
                && !pane.terminal.is_synchronized_update();
            if Instant::now() >= deadline {
                break;
            }
        }
        (focused_changed, visible_output)
    }

    /// Reap every child while preserving the current tab and pane when possible.
    pub fn reap_finished(&mut self, available: PaneRect) -> ReapResult {
        let mut result = ReapResult::default();
        for index in (0..self.tabs.len()).rev() {
            let tab = &mut self.tabs[index];
            let dead: Vec<_> = tab
                .panes
                .iter()
                .filter(|(_, p)| p.terminal.finished())
                .map(|(&id, _)| id)
                .collect();
            if dead.is_empty() {
                continue;
            }
            result.changed = true;
            result.failed |= dead.iter().any(|id| tab.panes[id].terminal.child_failed());
            if dead.len() == tab.panes.len() {
                self.remove_tab(index);
            } else {
                for id in dead {
                    tab.close_pane(id, available);
                }
            }
        }
        result
    }

    /// Number of tabs
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Relayout all panes in the active tab
    pub fn relayout_active(&mut self, available: PaneRect) {
        self.active_tab_mut().relayout(available);
    }

    /// Relayout all tabs (for screen resize)
    pub fn relayout_all(&mut self, available: PaneRect) {
        for tab in &mut self.tabs {
            tab.relayout(available);
        }
    }

    /// Get the active pane ID
    pub fn active_pane_id(&self) -> PaneId {
        self.active_tab().active_pane
    }

    /// Check if zoom is active
    pub fn is_zoomed(&self) -> bool {
        self.active_tab().zoomed_pane.is_some()
    }

    /// Resize all terminals in the active tab to match their pane rects
    pub fn resize_terminals_to_rects(&mut self, cell_w: f32, cell_h: f32) {
        Self::resize_tab_terminals(&mut self.tabs[self.active_tab], cell_w, cell_h);
    }

    /// Resize all terminals in ALL tabs to match their pane rects
    pub fn resize_all_terminals_to_rects(&mut self, cell_w: f32, cell_h: f32) {
        for tab in &mut self.tabs {
            Self::resize_tab_terminals(tab, cell_w, cell_h);
        }
    }

    fn resize_tab_terminals(tab: &mut Tab, cell_w: f32, cell_h: f32) {
        for pane in tab.panes.values_mut() {
            let cols = (pane.rect.width / cell_w).floor() as usize;
            let rows = (pane.rect.height / cell_h).floor() as usize;
            pane.terminal.resize_with_cells(cols.max(1), rows.max(1), cell_w as u32, cell_h as u32);
        }
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    fn terminal() -> Terminal {
        Terminal::for_test(40, 12)
    }

    #[test]
    fn a_login_after_the_whole_session_closed_starts_from_the_first_tab() {
        let area = PaneRect::new(0., 0., 800., 480.);
        let mut tabs = TabManager::new(terminal(), area);
        tabs.new_tab(terminal(), area);
        // The service drops every tab when the shared login process is gone.
        tabs.close_all();
        assert!(!tabs.reap_finished(area).changed);
        let id = tabs.new_tab(terminal(), area);
        assert_eq!(tabs.active_tab, 0);
        assert_eq!(tabs.active_pane_id(), id);
    }

    #[test]
    fn previous_pane_tracks_live_ids_across_swap_zoom_and_close() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        assert!(!tab.toggle_last_pane(area));
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Vertical, area);
        tab.focus(PaneId(0));
        assert!(tab.swap_active(NavDirection::Right, area));
        assert!(tab.toggle_zoom());
        for id in [PaneId(2), PaneId(0)] {
            assert!(tab.toggle_last_pane(area));
            assert_eq!(tab.active_pane, id);
            assert_eq!(tab.zoomed_pane, Some(id));
            assert_eq!(tab.active_pane().rect, area);
        }
        tab.close_pane(PaneId(2), area).unwrap();
        assert!(tab.toggle_last_pane(area));
        assert_eq!(tab.active_pane, PaneId(1));
    }

    #[test]
    fn unchanged_pane_commands_report_no_layout_change() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        assert!(!tab.toggle_zoom());
        assert!(!tab.navigate(NavDirection::Right, area));
        assert!(!tab.resize_active(0.05, Direction::Horizontal, area, 10., 20.));
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        assert!(tab.toggle_zoom());
        assert!(!tab.navigate(NavDirection::Right, area));
        assert!(tab.navigate(NavDirection::Left, area));
        assert!(tab.toggle_zoom());
        assert!(tab.resize_active(1., Direction::Horizontal, area, 10., 20.));
        assert!(!tab.resize_active(0.05, Direction::Horizontal, area, 10., 20.));
    }

    #[test]
    fn retained_tiles_and_dividers_follow_only_committed_layouts() {
        let area = PaneRect::new(0., 0., 809., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        assert_eq!(tab.layout.dividers[0].x, 404.);
        assert!(!tab.resize_active(0.1, Direction::Horizontal, area, 390., 20.));
        assert_eq!(tab.layout.dividers[0].x, 404.);
        assert!(tab.resize_active(0.1, Direction::Horizontal, area, 10., 20.));
        assert_eq!(tab.layout.dividers[0].x, 484.);
        tab.toggle_zoom();
        tab.relayout(area);
        let preview = tab.split_rect(Direction::Horizontal, 10., 20.).unwrap();
        tab.split(PaneId(2), terminal(), Direction::Horizontal, area);
        assert_eq!(tab.active_pane().rect, preview);
        assert_eq!(tab.layout.dividers.len(), 2);
        tab.close_active_pane(area);
        tab.close_active_pane(area);
        assert!(tab.layout.dividers.is_empty());
        assert_eq!(tab.layout.tiles, [(PaneId(0), area)]);
    }

    #[test]
    fn orientation_round_trip_preserves_nested_ratio_focus_and_minimum_cells() {
        let area = PaneRect::new(0., 0., 809., 609.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        assert!(!tab.toggle_split_orientation(area, 10., 20.));
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Vertical, area);
        assert!(tab.resize_active(0.1, Direction::Vertical, area, 10., 20.));
        let before = tab.layout.tiles.clone();
        assert!(!tab.toggle_split_orientation(area, 200., 20.));
        assert_eq!(tab.layout.tiles, before);
        assert!(tab.toggle_split_orientation(area, 10., 20.));
        assert_eq!(tab.layout.tiles[0], before[0]);
        assert_eq!(tab.layout.tile(PaneId(1)).unwrap().width, 235.);
        assert_eq!(tab.active_pane, PaneId(2));
        assert!(tab.toggle_split_orientation(area, 10., 20.));
        assert_eq!(tab.layout.tiles, before);
        assert!(tab.toggle_zoom());
        assert!(!tab.toggle_split_orientation(area, 10., 20.));
    }

    #[test]
    fn equalize_counts_panes_along_each_direction() {
        let area = PaneRect::new(0., 0., 1209., 609.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        assert!(!tab.equalize(area, 10., 20.));
        // Three columns, the last of them split into two rows.
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(3), terminal(), Direction::Vertical, area);
        assert!(tab.resize_active(0.2, Direction::Vertical, area, 10., 20.));
        assert!(tab.equalize(area, 10., 20.));
        let rects: Vec<_> = tab.layout.tiles.iter().map(|(_, r)| *r).collect();
        for rect in &rects { assert!((rect.width - rects[0].width).abs() <= 10., "{rects:?}"); }
        assert!((rects[2].height - rects[3].height).abs() <= 1., "{rects:?}");
        assert_eq!(tab.active_pane, PaneId(3));
        assert!(!tab.equalize(area, 10., 20.));
        assert!(tab.toggle_zoom());
        assert!(!tab.equalize(area, 10., 20.));
    }

    #[test]
    fn divider_drag_tracks_the_grabbed_gap_not_the_focused_pane() {
        let area = PaneRect::new(10., 20., 809., 609.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Vertical, area);
        tab.focus(PaneId(0));
        assert!(tab.grab_divider(409., 300., 10., 20.).is_none());
        assert!(tab.grab_divider(419., 300., 10., 20.).is_none());
        assert!(tab.grab_divider(200., 324., 10., 20.).is_none());
        let mut click = tab.grab_divider(410., 50., 10., 20.).unwrap();
        assert!(!click.motion(412., 80.));
        assert!(!tab.resize_divider(click, area, 10., 20.));
        let mut drag = tab.grab_divider(450., 327., 10., 20.).unwrap();
        assert!(!drag.motion(800., 327.));
        assert!(drag.motion(200., 427.));
        assert_eq!(drag.guide(), PaneRect::new(419., 423., 400., 3.));
        assert_eq!(tab.layout.dividers[1].y, 324.);
        assert!(tab.resize_divider(drag, area, 10., 20.));
        assert_eq!(tab.layout.dividers[1].y, 424.);
        assert_eq!(tab.active_pane, PaneId(0));
        assert_eq!(tab.active_pane().rect.width, 400.);
    }

    #[test]
    fn divider_drag_respects_nested_cells_and_rejects_stale_geometry() {
        let area = PaneRect::new(0., 0., 309., 300.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Horizontal, area);
        let mut drag = tab.grab_divider(154., 100., 20., 16.).unwrap();
        assert!(drag.motion(900., 100.));
        assert!(tab.resize_divider(drag, area, 20., 16.));
        assert_eq!(tab.layout.tile(PaneId(1)).unwrap().width, 20.);
        assert_eq!(tab.layout.tile(PaneId(2)).unwrap().width, 20.);
        let mut drag = tab.grab_divider(255., 100., 20., 16.).unwrap();
        assert!(drag.motion(154., 100.));
        tab.relayout(PaneRect::new(0., 0., 409., 300.));
        assert!(!tab.resize_divider(drag, area, 20., 16.));
        assert!(tab.toggle_zoom());
        assert!(tab.grab_divider(tab.layout.dividers[0].x, 100., 20., 16.).is_none());
    }

    #[test]
    fn closing_the_hidden_pane_clears_zoom() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.toggle_zoom();
        assert_eq!(tab.zoomed_pane, Some(PaneId(1)));
        tab.close_pane(PaneId(0), area).unwrap();
        assert_eq!(tab.zoomed_pane, None);
    }

    #[test]
    fn zoomed_resize_cannot_move_an_invisible_divider() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        let before = tab.active_pane().rect;
        tab.toggle_zoom();
        tab.relayout(area);
        assert!(!tab.resize_active(0.05, Direction::Horizontal, area, 10., 20.));
        tab.toggle_zoom();
        tab.relayout(area);
        assert_eq!(tab.active_pane().rect, before);
    }

    #[test]
    fn spanning_pane_has_no_diagonal_neighbor_at_screen_edges() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Vertical, area);
        assert!(tab.navigate(NavDirection::Left, area));
        assert_eq!(tab.active_pane, PaneId(0));
        assert!(!tab.navigate(NavDirection::Up, area));
        assert!(!tab.swap_active(NavDirection::Down, area));
        assert_eq!(tab.active_pane().rect.height, area.height);
    }

    #[test]
    fn returning_across_an_even_split_recalls_the_last_side() {
        // Include a single pixel of rounding in an otherwise even split.
        for height in [600., 601.] {
            let area = PaneRect::new(0., 0., 1000., height);
            let mut tab = Tab::new(PaneId(0), terminal(), area);
            tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
            tab.split(PaneId(2), terminal(), Direction::Vertical, area);
            assert!(tab.navigate(NavDirection::Left, area));
            assert!(tab.navigate(NavDirection::Right, area));
            assert_eq!(tab.active_pane, PaneId(2));
            assert!(tab.navigate(NavDirection::Up, area));
            assert!(tab.navigate(NavDirection::Left, area));
            tab.toggle_zoom();
            tab.relayout(area);
            assert!(tab.navigate(NavDirection::Right, area));
            assert_eq!(tab.zoomed_pane, Some(PaneId(1)));
        }
    }

    #[test]
    fn longer_edge_still_wins_over_recent_focus() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Vertical, area);
        assert!(tab.resize_active(0.1, Direction::Vertical, area, 10., 20.));
        assert!(tab.navigate(NavDirection::Left, area));
        assert!(tab.navigate(NavDirection::Right, area));
        assert_eq!(tab.active_pane, PaneId(1));
    }

    #[test]
    fn close_returns_to_the_last_focused_pane_in_the_surviving_split() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Vertical, area);
        assert!(tab.navigate(NavDirection::Left, area));
        assert_eq!(tab.close_active_pane(area), Some(PaneId(2)));
        assert_eq!(tab.active_pane, PaneId(2));
        tab.close_pane(PaneId(1), area);
        assert_eq!(tab.active_pane, PaneId(2));
    }

    #[test]
    fn close_prefers_a_local_sibling_even_after_a_swap_and_zoom() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Vertical, area);
        assert!(tab.swap_active(NavDirection::Up, area));
        tab.focus(PaneId(0));
        tab.focus(PaneId(2));
        tab.toggle_zoom();
        assert_eq!(tab.close_active_pane(area), Some(PaneId(1)));
        assert_eq!(tab.active_pane, PaneId(1));
        assert!(tab.zoomed_pane.is_none());
    }

    #[test]
    fn exchange_keeps_focus_and_nested_split_geometry() {
        let area = PaneRect::new(0., 0., 1000., 600.);
        let mut tab = Tab::new(PaneId(0), terminal(), area);
        tab.split(PaneId(1), terminal(), Direction::Horizontal, area);
        tab.split(PaneId(2), terminal(), Direction::Vertical, area);
        let original = tab.panes[&PaneId(0)].rect;
        let moved = tab.active_pane().rect;
        tab.active_pane_mut().terminal.process_output(b"work");
        assert!(!tab.swap_active(NavDirection::Down, area));
        assert!(tab.swap_active(NavDirection::Left, area));
        assert_eq!(tab.active_pane, PaneId(2));
        assert_eq!(tab.active_pane().rect, original);
        assert_eq!(tab.panes[&PaneId(0)].rect, moved);
        assert_eq!(tab.active_pane().terminal.grid.cell(0, 0).grapheme, "w");
        tab.toggle_zoom();
        assert!(!tab.swap_active(NavDirection::Right, area));
    }

    #[test]
    fn joining_service_tabs_requires_the_same_known_login_in_all_panes() {
        assert!(!same_login(None, [None].into_iter()));
        assert!(!same_login(Some(1000), [Some(1000), None].into_iter()));
        assert!(!same_login(Some(1000), [Some(1001), Some(1000)].into_iter()));
        assert!(same_login(Some(1000), [Some(1000), Some(1000)].into_iter()));
    }

    #[test]
    fn moving_a_live_pane_preserves_its_grid_and_neighbors() {
        let area = PaneRect::new(0., 0., 809., 609.);
        let mut tabs = TabManager::new(terminal(), area);
        assert!(!tabs.detach_pane(area, 10., 20.));
        let other = tabs.new_tab(terminal(), area);
        tabs.select_tab(0);
        let id = tabs.split(Direction::Horizontal, terminal(), area);
        tabs.active_terminal_mut().process_output(b"work");
        assert!(tabs.active_tab_mut().toggle_zoom());
        assert!(tabs.detach_pane(area, 10., 20.));
        assert_eq!(tabs.active_tab, 1);
        assert_eq!(tabs.active_pane_id(), id);
        assert_eq!(tabs.tabs[2].active_pane, other);
        assert!(tabs.toggle_last_tab());
        assert!(!tabs.is_zoomed());
        assert!(tabs.toggle_last_tab());
        assert!(!tabs.join_tab(Direction::Horizontal, area, 500., 20., false));
        assert_eq!(tabs.tab_count(), 3);
        assert_eq!(tabs.active_pane_id(), id);
        assert!(tabs.join_tab(Direction::Horizontal, area, 10., 20., false));
        assert_eq!(tabs.active_pane_id(), id);
        assert_eq!(tabs.active_terminal().grid.cell(0, 0).grapheme, "w");
        assert_eq!(tabs.tabs[1].active_pane, other);
        assert!(!tabs.toggle_last_tab());
        assert!(tabs.active_tab_mut().toggle_last_pane(area));
        assert_eq!(tabs.active_pane_id(), PaneId(0));
    }

    #[test]
    fn reordering_preserves_neighbors_zoom_and_focus_history() {
        let area = PaneRect::new(0., 0., 800., 480.);
        let mut tabs = TabManager::new(terminal(), area);
        let first = tabs.active_pane_id();
        let second = tabs.new_tab(terminal(), area);
        let third = tabs.new_tab(terminal(), area);
        let split = tabs.split(Direction::Vertical, terminal(), area);
        assert!(tabs.active_tab_mut().toggle_zoom());
        tabs.active_terminal_mut().grid.clear_dirty();
        assert!(!tabs.move_active_tab(3));
        assert!(!tabs.move_active_tab(2));
        assert!(tabs.move_active_tab(0));
        assert_eq!(tabs.active_pane_id(), split);
        assert!(tabs.is_zoomed());
        assert!(tabs.active_tab().panes.contains_key(&third));
        assert!(!tabs.active_terminal().grid.has_dirty_rows());
        assert_eq!(tabs.tabs[1].active_pane, first);
        assert!(tabs.toggle_last_tab());
        assert_eq!(tabs.active_pane_id(), second);
        assert!(tabs.toggle_last_tab());
        assert_eq!(tabs.active_pane_id(), split);
        assert!(tabs.close_active_tab());
        assert_eq!(tabs.active_pane_id(), second);
    }

    #[test]
    fn last_tab_tracks_selection_and_removal_without_retargeting() {
        let area = PaneRect::new(0., 0., 800., 480.);
        let mut tabs = TabManager::new(terminal(), area);
        tabs.active_terminal_mut().grid.clear_dirty();
        assert!(!tabs.toggle_last_tab());
        assert!(!tabs.prev_tab(true) && !tabs.next_tab(true) && !tabs.select_tab(0));
        assert!(!tabs.active_terminal().grid.has_dirty_rows());
        let second = tabs.new_tab(terminal(), area);
        let third = tabs.new_tab(terminal(), area);
        tabs.remove_tab(0);
        assert!(tabs.toggle_last_tab());
        assert_eq!(tabs.active_pane_id(), second);
        tabs.select_tab(tabs.active_tab);
        assert!(tabs.toggle_last_tab());
        assert_eq!(tabs.active_pane_id(), third);
        tabs.remove_tab(0);
        assert!(!tabs.toggle_last_tab());
        assert_eq!(tabs.active_pane_id(), third);
    }

    #[test]
    fn tab_repeat_stops_without_changing_focus_or_damage_at_the_edge() {
        let area = PaneRect::new(0., 0., 800., 480.);
        let mut tabs = TabManager::new(terminal(), area);
        tabs.new_tab(terminal(), area);
        tabs.new_tab(terminal(), area);
        tabs.active_terminal_mut().grid.clear_dirty();
        assert!(!tabs.next_tab(false));
        assert!(!tabs.active_terminal().grid.has_dirty_rows());
        assert!(tabs.next_tab(true));
        assert_eq!(tabs.active_tab, 0);
        assert!(!tabs.prev_tab(false));
        assert!(tabs.prev_tab(true));
        assert_eq!(tabs.active_tab, 2);
        assert!(tabs.prev_tab(false));
        assert_eq!(tabs.active_tab, 1);
        assert!(tabs.next_tab(false));
    }

    #[test]
    fn close_follows_surviving_tab_history_but_toggle_never_substitutes() {
        let area = PaneRect::new(0., 0., 800., 480.);
        let mut tabs = TabManager::new(terminal(), area);
        let second = tabs.new_tab(terminal(), area);
        let third = tabs.new_tab(terminal(), area);
        tabs.new_tab(terminal(), area);
        assert!(tabs.select_tab(0));
        tabs.remove_tab(3);
        assert!(!tabs.toggle_last_tab());
        assert!(tabs.close_active_tab());
        assert_eq!(tabs.active_pane_id(), third);
        assert!(tabs.close_active_pane(area));
        assert_eq!(tabs.active_pane_id(), second);
        tabs.remove_tab(0);
        let first = tabs.new_tab(terminal(), area);
        assert!(!tabs.toggle_last_tab());
        tabs.new_tab(terminal(), area);
        assert!(tabs.toggle_last_tab());
        assert_eq!(tabs.active_pane_id(), first);
    }

    #[test]
    fn visibility_follows_tab_zoom_and_vt_ownership() {
        let area = PaneRect::new(0., 0., 800., 480.);
        let mut tabs = TabManager::new(terminal(), area);
        let id = tabs.next_pane_id();
        tabs.active_tab_mut().split(id, terminal(), Direction::Horizontal, area);
        let visible = |tabs: &TabManager, id| {
            tabs.tabs[0].panes[&id].terminal.grid.visibility_report() == b"\x1b[?999;1n"
        };
        tabs.update_visibility(true);
        assert!(visible(&tabs, PaneId(0)) && visible(&tabs, id));
        tabs.active_tab_mut().toggle_zoom();
        tabs.update_visibility(true);
        assert!(!visible(&tabs, PaneId(0)) && visible(&tabs, id));
        tabs.new_tab(terminal(), area);
        tabs.update_visibility(true);
        assert!(!visible(&tabs, id));
        tabs.update_visibility(false);
        assert_eq!(tabs.active_terminal_mut().grid.visibility_report(), b"\x1b[?999;2n");
    }

    #[test]
    fn notification_target_survives_tab_switch_and_zoom_but_not_close() {
        let area = PaneRect::new(0., 0., 800., 480.);
        let mut tabs = TabManager::new(terminal(), area);
        tabs.active_terminal_mut().process_output(b"\x1b]9;build complete\x07");
        let id = tabs.next_pane_id();
        tabs.active_tab_mut().split(id, terminal(), Direction::Horizontal, area);
        tabs.active_tab_mut().toggle_zoom();
        tabs.new_tab(terminal(), area);
        let rows = tabs.notification_rows(false);
        let target = (rows[0].0, rows[0].1.timestamp);
        assert!(tabs.visit_notification(target, false, area));
        assert_eq!(tabs.active_tab, 0);
        assert_eq!(tabs.active_tab().zoomed_pane, Some(PaneId(0)));
        assert_eq!(tabs.active_tab().active_pane().rect, area);
        assert!(tabs.close_active_tab());
        assert!(!tabs.visit_notification(target, false, area));
        assert!(tabs.notification_rows(false).is_empty());
    }
}

/// Random pane and tab operations keep every pane on screen exactly once.
#[cfg(test)]
mod random_tests {
    use super::*;

    fn check(tabs: &TabManager, area: PaneRect) -> Result<(), String> {
        let mut ids = std::collections::HashSet::new();
        if tabs.active_tab >= tabs.tabs.len() { return Err("no active tab".into()); }
        for tab in &tabs.tabs {
            let tiles = &tab.layout.tiles;
            if tiles.len() != tab.panes.len() || !tiles.iter().all(|(id, _)| tab.panes.contains_key(id) && ids.insert(*id)) {
                return Err(format!("tiles {tiles:?} do not match the panes"));
            }
            if !tab.panes.contains_key(&tab.active_pane) { return Err("no active pane".into()); }
            if tab.zoomed_pane.is_some_and(|id| id != tab.active_pane || tab.panes.len() == 1) { return Err("zoomed pane".into()); }
            for (i, (id, r)) in tiles.iter().enumerate() {
                let want = if tab.zoomed_pane == Some(*id) { area } else { *r };
                if tab.panes[id].rect != want { return Err(format!("pane {id:?} is at {:?}, not {want:?}", tab.panes[id].rect)); }
                // Too many panes for the area leave some without a size.
                if r.width == 0.0 || r.height == 0.0 { continue; }
                let inside = r.x >= area.x - 0.5 && r.y >= area.y - 0.5 && r.x + r.width <= area.x + area.width + 0.5
                    && r.y + r.height <= area.y + area.height + 0.5 && r.width >= 0.0 && r.height >= 0.0;
                if !inside { return Err(format!("{r:?} outside {area:?}")); }
                if tiles[..i].iter().any(|(_, o)| r.width > 0.0 && r.height > 0.0 && o.width > 0.0 && o.height > 0.0
                    && r.x < o.x + o.width && o.x < r.x + r.width && r.y < o.y + o.height && o.y < r.y + r.height) {
                    return Err(format!("overlap at {r:?}"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn random_pane_operations_keep_a_valid_layout() {
        let term = || Terminal::test_with_scrollback(10, 5, 10);
        let (cell_w, cell_h) = (9.0, 19.0);
        for seed in 1..400u64 {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let mut n = |n: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 11) as usize % n
            };
            let mut area = PaneRect::new(8.0, 8.0, 900.0, 600.0);
            let mut tabs = TabManager::new(term(), area);
            let mut log = Vec::new();
            for _ in 0..40 {
                let op = n(18);
                let dir = [Direction::Horizontal, Direction::Vertical][n(2)];
                let nav = [NavDirection::Left, NavDirection::Right, NavDirection::Up, NavDirection::Down][n(4)];
                let (x, y) = (n(920) as f32, n(620) as f32);
                match op {
                    0..=4 => if tabs.active_tab().split_rect(dir, cell_w, cell_h).is_some() { tabs.split(dir, term(), area); },
                    5 => { tabs.active_tab_mut().close_active_pane(area); }
                    6 => { tabs.active_tab_mut().navigate(nav, area); }
                    7 => { tabs.active_tab_mut().swap_active(nav, area); }
                    8 => { tabs.active_tab_mut().resize_active([-0.3, -0.05, 0.05, 0.3][n(4)], dir, area, cell_w, cell_h); }
                    9 => { if tabs.active_tab_mut().toggle_zoom() { tabs.relayout_active(area); } }
                    10 => { tabs.detach_pane(area, cell_w, cell_h); }
                    11 => { tabs.join_tab(dir, area, cell_w, cell_h, false); }
                    12 => { tabs.active_tab_mut().equalize(area, cell_w, cell_h); }
                    13 => { tabs.active_tab_mut().toggle_split_orientation(area, cell_w, cell_h); }
                    14 => if let Some(mut drag) = tabs.active_tab().grab_divider(x, y, cell_w, cell_h) {
                        drag.motion(n(920) as f32, n(620) as f32);
                        tabs.active_tab_mut().resize_divider(drag, area, cell_w, cell_h);
                    },
                    15 => { tabs.select_tab(x as usize % tabs.tabs.len()); tabs.active_tab_mut().toggle_last_pane(area); }
                    16 => { tabs.new_tab(term(), area); }
                    _ => {
                        area = PaneRect::new(8.0, 8.0, 20.0 + x, 30.0 + y);
                        tabs.relayout_all(area);
                    }
                }
                tabs.resize_terminals_to_rects(cell_w, cell_h);
                log.push(op);
                check(&tabs, area).unwrap_or_else(|e| panic!("seed {seed} after {log:?}: {e}"));
            }
        }
    }
}
