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
}

impl Workspace {
    pub fn new(id: WorkspaceId, name: impl Into<String>, pinned: bool) -> Self {
        Self {
            id,
            name: name.into(),
            pinned,
            layout: LayoutMode::Floating,
            windows: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloakDiff {
    pub to_cloak: Vec<WindowId>,
    pub to_uncloak: Vec<WindowId>,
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
        Self {
            monitor_id,
            active_workspace: 1,
            workspaces: vec![
                Workspace::new(1, "1", true),
                Workspace::new(2, "2", true),
                Workspace::new(3, "3", false),
            ],
            next_id: 4,
        }
    }

    pub fn active(&self) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.id == self.active_workspace)
    }

    pub fn ensure_trailing_empty_workspace(&mut self) {
        let needs_empty = self
            .workspaces
            .last()
            .map(|w| !w.windows.is_empty())
            .unwrap_or(true);
        if needs_empty {
            let id = self.next_id;
            self.next_id += 1;
            self.workspaces.push(Workspace::new(id, id.to_string(), false));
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
}

impl WorkspaceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_monitor(&mut self, monitor_id: MonitorId) {
        self.monitors
            .entry(monitor_id)
            .or_insert_with(|| MonitorWorkspaces::new(monitor_id));
    }

    pub fn monitor(&self, monitor_id: MonitorId) -> Option<&MonitorWorkspaces> {
        self.monitors.get(&monitor_id)
    }

    pub fn register_window(&mut self, monitor_id: MonitorId, window_id: WindowId) {
        self.register_monitor(monitor_id);
        if let Some(mon) = self.monitors.get_mut(&monitor_id) {
            if mon.workspaces.iter().any(|w| w.windows.contains(&window_id)) {
                return;
            }
            let active_id = mon.active_workspace;
            if let Some(ws) = mon.workspaces.iter_mut().find(|w| w.id == active_id) {
                ws.windows.push(window_id);
            }
            mon.ensure_trailing_empty_workspace();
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
        let to_uncloak = mon
            .workspaces
            .iter()
            .find(|w| w.id == target_ws)
            .map(|w| w.windows.clone())
            .unwrap_or_default();

        mon.active_workspace = target_ws;
        mon.prune_empty_unpinned();
        mon.ensure_trailing_empty_workspace();

        CloakDiff {
            to_cloak,
            to_uncloak,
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
        mon.ensure_trailing_empty_workspace();

        if target_ws == active {
            CloakDiff {
                to_cloak: vec![],
                to_uncloak: vec![window_id],
            }
        } else {
            CloakDiff {
                to_cloak: vec![window_id],
                to_uncloak: vec![],
            }
        }
    }

    pub fn create_workspace(&mut self, monitor_id: MonitorId) -> Option<WorkspaceId> {
        let mon = self.monitors.get_mut(&monitor_id)?;
        let id = mon.next_id;
        mon.next_id += 1;
        mon.workspaces.push(Workspace::new(id, id.to_string(), true));
        Some(id)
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
}
