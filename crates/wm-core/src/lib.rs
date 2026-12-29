pub mod settings;
pub mod tiling;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type MonitorId = usize;
pub type WorkspaceId = u32;
pub type WindowId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutMode {
    Floating,
    AutoTile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub pinned: bool,
    pub layout: LayoutMode,
    pub windows: Vec<WindowId>,
    /// Remembers the last focused window inside this Space so switching back restores exact focus!
    #[serde(default)]
    pub last_focused: Option<WindowId>,
}

impl Workspace {
    pub fn new(id: WorkspaceId, name: impl Into<String>, pinned: bool) -> Self {
        Self {
            id,
            name: name.into(),
            pinned,
            layout: LayoutMode::Floating,
            windows: Vec::new(),
            last_focused: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloakDiff {
    pub to_cloak: Vec<WindowId>,
    pub to_uncloak: Vec<WindowId>,
    /// Preferred window to focus after uncloaking (the workspace's last focused window if still present).
    pub preferred_focus: Option<WindowId>,
}

#[derive(Debug, Clone)]
pub struct MonitorWorkspaces {
    pub monitor_id: MonitorId,
    pub active_workspace: WorkspaceId,
    pub workspaces: Vec<Workspace>,
    next_id: WorkspaceId,
}

impl MonitorWorkspaces {
    pub fn new(monitor_id: MonitorId) -> Self {
        Self::with_default_layout(monitor_id, LayoutMode::Floating)
    }

    pub fn with_default_layout(monitor_id: MonitorId, default_layout: LayoutMode) -> Self {
        let mut ws1 = Workspace::new(1, "1", true);
        ws1.layout = default_layout;
        let mut ws2 = Workspace::new(2, "2", true);
        ws2.layout = default_layout;
        let mut ws3 = Workspace::new(3, "3", false);
        ws3.layout = default_layout;
        Self {
            monitor_id,
            active_workspace: 1,
            workspaces: vec![ws1, ws2, ws3],
            next_id: 4,
        }
    }

    pub fn active(&self) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.id == self.active_workspace)
    }

    pub fn ensure_trailing_empty_workspace(&mut self, default_layout: LayoutMode) {
        let needs_empty = self
            .workspaces
            .last()
            .map(|w| !w.windows.is_empty())
            .unwrap_or(true);
        if needs_empty {
            let id = self.next_id;
            self.next_id += 1;
            let mut ws = Workspace::new(id, id.to_string(), false);
            ws.layout = default_layout;
            self.workspaces.push(ws);
        }
    }

    pub fn prune_empty_unpinned(&mut self) {
        let last_id = self.workspaces.last().map(|w| w.id);
        let active = self.active_workspace;
        self.workspaces.retain(|w| {
            w.pinned || !w.windows.is_empty() || w.id == active || Some(w.id) == last_id
        });
    }
}

/// Platform-agnostic Per-Monitor Workspace Manager (GNOME/Niri N+1 dynamic + COSMIC per-workspace layout).
#[derive(Debug, Default)]
pub struct WorkspaceManager {
    monitors: BTreeMap<MonitorId, MonitorWorkspaces>,
    default_layout: LayoutMode,
}

impl Default for LayoutMode {
    fn default() -> Self {
        Self::Floating
    }
}

impl WorkspaceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_default_layout(&mut self, layout: LayoutMode) {
        self.default_layout = layout;
    }

    pub fn default_layout(&self) -> LayoutMode {
        self.default_layout
    }

    pub fn register_monitor(&mut self, monitor_id: MonitorId) {
        let dl = self.default_layout;
        self.monitors
            .entry(monitor_id)
            .or_insert_with(|| MonitorWorkspaces::with_default_layout(monitor_id, dl));
    }

    pub fn monitor(&self, monitor_id: MonitorId) -> Option<&MonitorWorkspaces> {
        self.monitors.get(&monitor_id)
    }

    pub fn all_monitors(&self) -> impl Iterator<Item = &MonitorWorkspaces> {
        self.monitors.values()
    }

    /// Finds which `(monitor_id, workspace_id)` currently owns `window_id` across all monitors.
    pub fn locate_window(&self, window_id: WindowId) -> Option<(MonitorId, WorkspaceId)> {
        for (&mon_id, mon) in &self.monitors {
            for ws in &mon.workspaces {
                if ws.windows.contains(&window_id) {
                    return Some((mon_id, ws.id));
                }
            }
        }
        None
    }

    /// Ensures `window_id` is registered on `monitor_id`.
    /// If the user dragged the window from another monitor, migrates it cleanly into
    /// `monitor_id`'s active workspace without leaving a ghost entry on the old monitor.
    pub fn sync_window_monitor(&mut self, monitor_id: MonitorId, window_id: WindowId) {
        if let Some((current_mon, _)) = self.locate_window(window_id) {
            if current_mon == monitor_id {
                return;
            }
            self.remove_window(window_id);
        }
        self.register_window(monitor_id, window_id);
    }

    pub fn register_window(&mut self, monitor_id: MonitorId, window_id: WindowId) {
        self.register_monitor(monitor_id);
        let dl = self.default_layout;
        if let Some(mon) = self.monitors.get_mut(&monitor_id) {
            if mon.workspaces.iter().any(|w| w.windows.contains(&window_id)) {
                return;
            }
            let active_id = mon.active_workspace;
            if let Some(ws) = mon.workspaces.iter_mut().find(|w| w.id == active_id) {
                ws.windows.push(window_id);
            }
            mon.ensure_trailing_empty_workspace(dl);
        }
    }

    /// Records that `window_id` is now the most recently focused window in its workspace.
    pub fn record_focus(&mut self, monitor_id: MonitorId, window_id: WindowId) {
        if let Some(mon) = self.monitors.get_mut(&monitor_id) {
            for ws in &mut mon.workspaces {
                if ws.windows.contains(&window_id) {
                    ws.last_focused = Some(window_id);
                    break;
                }
            }
        }
    }

    /// Switches active workspace on a single monitor independently of all other monitors.
    pub fn switch_workspace(
        &mut self,
        monitor_id: MonitorId,
        target_ws: WorkspaceId,
    ) -> CloakDiff {
        let Some(mon) = self.monitors.get_mut(&monitor_id) else {
            return CloakDiff::default();
        };

        if mon.active_workspace == target_ws
            || !mon.workspaces.iter().any(|w| w.id == target_ws)
        {
            return CloakDiff::default();
        }

        let prev_ws = mon.active_workspace;
        let to_cloak = mon
            .workspaces
            .iter()
            .find(|w| w.id == prev_ws)
            .map(|w| w.windows.clone())
            .unwrap_or_default();
        let (to_uncloak, preferred_focus) = mon
            .workspaces
            .iter()
            .find(|w| w.id == target_ws)
            .map(|w| {
                let pref = w
                    .last_focused
                    .filter(|h| w.windows.contains(h))
                    .or_else(|| w.windows.first().copied());
                (w.windows.clone(), pref)
            })
            .unwrap_or_default();

        mon.active_workspace = target_ws;
        mon.prune_empty_unpinned();
        mon.ensure_trailing_empty_workspace(self.default_layout);

        CloakDiff {
            to_cloak,
            to_uncloak,
            preferred_focus,
        }
    }

    /// Moves a window to another workspace on the same monitor and returns cloak delta.
    pub fn move_window_to_workspace(
        &mut self,
        monitor_id: MonitorId,
        window_id: WindowId,
        target_ws: WorkspaceId,
    ) -> CloakDiff {
        let Some(mon) = self.monitors.get_mut(&monitor_id) else {
            return CloakDiff::default();
        };
        if !mon.workspaces.iter().any(|w| w.id == target_ws) {
            return CloakDiff::default();
        }

        for ws in &mut mon.workspaces {
            ws.windows.retain(|&w| w != window_id);
        }
        if let Some(dest) = mon.workspaces.iter_mut().find(|w| w.id == target_ws) {
            dest.windows.push(window_id);
        }

        let active = mon.active_workspace;
        mon.prune_empty_unpinned();
        mon.ensure_trailing_empty_workspace(self.default_layout);

        if target_ws == active {
            CloakDiff {
                to_cloak: vec![],
                to_uncloak: vec![window_id],
                preferred_focus: Some(window_id),
            }
        } else {
            CloakDiff {
                to_cloak: vec![window_id],
                to_uncloak: vec![],
                preferred_focus: None,
            }
        }
    }

    pub fn create_workspace(&mut self, monitor_id: MonitorId) -> Option<WorkspaceId> {
        let dl = self.default_layout;
        let mon = self.monitors.get_mut(&monitor_id)?;
        let id = mon.next_id;
        mon.next_id += 1;
        let mut ws = Workspace::new(id, id.to_string(), true);
        ws.layout = dl;
        mon.workspaces.push(ws);
        Some(id)
    }

    /// Removes a workspace (never removes the last remaining workspace).
    /// Any windows currently inside `ws_id` are safely moved to the fallback workspace
    /// (the first remaining workspace), returning the `CloakDiff` needed to keep visibility synced.
    pub fn remove_workspace(
        &mut self,
        monitor_id: MonitorId,
        ws_id: WorkspaceId,
    ) -> Option<CloakDiff> {
        let mon = self.monitors.get_mut(&monitor_id)?;
        if mon.workspaces.len() <= 1 {
            return None;
        }
        let pos = mon.workspaces.iter().position(|w| w.id == ws_id)?;
        let removed = mon.workspaces.remove(pos);
        let fallback_idx = pos.saturating_sub(1).min(mon.workspaces.len() - 1);
        let fallback_id = mon.workspaces[fallback_idx].id;

        for w in &removed.windows {
            if !mon.workspaces[fallback_idx].windows.contains(w) {
                mon.workspaces[fallback_idx].windows.push(*w);
            }
        }

        let mut diff = CloakDiff::default();
        if mon.active_workspace == ws_id {
            mon.active_workspace = fallback_id;
            // Everything in fallback_id should be uncloaked
            diff.to_uncloak = mon.workspaces[fallback_idx].windows.clone();
        } else if mon.active_workspace == fallback_id {
            // Moved windows entered the active workspace -> uncloak them
            diff.to_uncloak = removed.windows;
        }
        Some(diff)
    }

    /// Removes a closed window from whichever monitor/workspace currently holds it.
    pub fn remove_window(&mut self, window_id: WindowId) {
        let dl = self.default_layout;
        for mon in self.monitors.values_mut() {
            let mut changed = false;
            for ws in &mut mon.workspaces {
                let before = ws.windows.len();
                ws.windows.retain(|&w| w != window_id);
                if ws.windows.len() != before {
                    changed = true;
                }
            }
            if changed {
                mon.prune_empty_unpinned();
                mon.ensure_trailing_empty_workspace(dl);
            }
        }
    }

    /// Cycles to the previous (`delta = -1`) or next (`delta = +1`) workspace on a monitor.
    pub fn cycle_workspace(&mut self, monitor_id: MonitorId, delta: isize) -> CloakDiff {
        let Some(mon) = self.monitors.get(&monitor_id) else {
            return CloakDiff::default();
        };
        if mon.workspaces.len() <= 1 {
            return CloakDiff::default();
        }
        let Some(idx) = mon
            .workspaces
            .iter()
            .position(|w| w.id == mon.active_workspace)
        else {
            return CloakDiff::default();
        };
        let len = mon.workspaces.len() as isize;
        let next_idx = ((idx as isize + delta).rem_euclid(len)) as usize;
        let target_id = mon.workspaces[next_idx].id;
        self.switch_workspace(monitor_id, target_id)
    }

    /// Finds which workspace currently owns a given window on a monitor.
    pub fn workspace_of_window(
        &self,
        monitor_id: MonitorId,
        window_id: WindowId,
    ) -> Option<WorkspaceId> {
        let mon = self.monitors.get(&monitor_id)?;
        mon.workspaces
            .iter()
            .find(|ws| ws.windows.contains(&window_id))
            .map(|ws| ws.id)
    }

    /// Toggles Pop!_OS COSMIC Hybrid Auto-Tiling ON/OFF for the currently active workspace.
    pub fn toggle_active_layout(&mut self, monitor_id: MonitorId) -> LayoutMode {
        let Some(mon) = self.monitors.get_mut(&monitor_id) else {
            return LayoutMode::Floating;
        };
        let active_id = mon.active_workspace;
        if let Some(ws) = mon.workspaces.iter_mut().find(|w| w.id == active_id) {
            ws.layout = match ws.layout {
                LayoutMode::Floating => LayoutMode::AutoTile,
                LayoutMode::AutoTile => LayoutMode::Floating,
            };
            return ws.layout;
        }
        LayoutMode::Floating
    }

    pub fn active_layout(&self, monitor_id: MonitorId) -> LayoutMode {
        self.monitors
            .get(&monitor_id)
            .and_then(|m| m.active())
            .map(|w| w.layout)
            .unwrap_or(LayoutMode::Floating)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_per_monitor_workspace_switching() {
        let mut mgr = WorkspaceManager::new();
        mgr.register_window(100, 1001);
        mgr.register_window(200, 2001);

        // Switch Monitor 100 from WS 1 -> WS 2
        let diff = mgr.switch_workspace(100, 2);
        assert_eq!(diff.to_cloak, vec![1001]);
        assert!(diff.to_uncloak.is_empty());

        // Monitor 200 must remain untouched on WS 1
        assert_eq!(mgr.monitor(200).unwrap().active_workspace, 1);
        assert_eq!(mgr.monitor(100).unwrap().active_workspace, 2);

        // Switch Monitor 100 back to WS 1
        let diff_back = mgr.switch_workspace(100, 1);
        assert!(diff_back.to_cloak.is_empty());
        assert_eq!(diff_back.to_uncloak, vec![1001]);
    }

    #[test]
    fn dynamic_trailing_workspace_grows_when_last_populated() {
        let mut mgr = WorkspaceManager::new();
        mgr.register_monitor(100);
        // Move to WS 3 (last workspace) and add a window -> WS 4 should spawn automatically
        mgr.switch_workspace(100, 3);
        mgr.register_window(100, 5001);
        let mon = mgr.monitor(100).unwrap();
        assert_eq!(mon.workspaces.len(), 4);
        assert_eq!(mon.workspaces.last().unwrap().id, 4);
    }

    #[test]
    fn cycles_and_removes_windows_cleanly() {
        let mut mgr = WorkspaceManager::new();
        mgr.register_window(100, 42);
        assert_eq!(mgr.workspace_of_window(100, 42), Some(1));

        let diff = mgr.cycle_workspace(100, 1);
        assert_eq!(diff.to_cloak, vec![42]);
        assert_eq!(mgr.monitor(100).unwrap().active_workspace, 2);

        // Wrap backwards from WS 1 -> last workspace
        mgr.cycle_workspace(100, -1);
        assert_eq!(mgr.monitor(100).unwrap().active_workspace, 1);

        mgr.remove_window(42);
        assert_eq!(mgr.workspace_of_window(100, 42), None);
    }

    #[test]
    fn remove_workspace_safely_relocates_windows_to_fallback() {
        let mut mgr = WorkspaceManager::new();
        mgr.register_monitor(100);
        mgr.switch_workspace(100, 2);
        mgr.register_window(100, 777);
        assert_eq!(mgr.workspace_of_window(100, 777), Some(2));

        let diff = mgr.remove_workspace(100, 2).expect("WS 2 should be removed");
        assert_eq!(mgr.monitor(100).unwrap().active_workspace, 1);
        assert_eq!(mgr.workspace_of_window(100, 777), Some(1));
        assert!(diff.to_uncloak.contains(&777));
    }

    #[test]
    fn remembers_last_focused_window_per_workspace() {
        let mut mgr = WorkspaceManager::new();
        mgr.register_monitor(100);
        mgr.register_window(100, 10);
        mgr.register_window(100, 20);
        mgr.record_focus(100, 20);

        // Switch away to WS 2 then back to WS 1 -> should prefer window 20!
        let _ = mgr.switch_workspace(100, 2);
        let diff_back = mgr.switch_workspace(100, 1);
        assert_eq!(diff_back.preferred_focus, Some(20));
    }

    #[test]
    fn sync_window_monitor_migrates_window_across_displays_cleanly() {
        let mut mgr = WorkspaceManager::new();
        mgr.register_monitor(100);
        mgr.register_monitor(200);
        mgr.sync_window_monitor(100, 55);
        assert_eq!(mgr.locate_window(55), Some((100, 1)));

        // Dragged from primary monitor (100) to secondary monitor (200)
        mgr.sync_window_monitor(200, 55);
        assert_eq!(mgr.locate_window(55), Some((200, 1)));
        assert_eq!(mgr.workspace_of_window(100, 55), None);
        assert_eq!(mgr.workspace_of_window(200, 55), Some(1));
    }
}
