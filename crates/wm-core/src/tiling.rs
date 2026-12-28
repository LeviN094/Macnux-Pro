//! Pop!_OS COSMIC-inspired Per-Workspace Hybrid Auto-Tiling layout engine.
//!
//! Pure, deterministic Master-Stack geometry with configurable outer/inner gaps.

use crate::WindowId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl TileRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }
}

/// Computes non-overlapping Master-Stack tile rectangles for `windows` inside `area`.
///
/// - 1 window: fills `area` inset by `outer_gap`.
/// - 2 windows: balanced 50/50 side-by-side split (or `master_ratio` if customized) with `inner_gap`.
/// - 3+ windows: Master left (`master_ratio`, e.g. `0.55`) + evenly stacked right column with `inner_gap`.
pub fn compute_master_stack_layout(
    area: TileRect,
    windows: &[WindowId],
    outer_gap: i32,
    inner_gap: i32,
    master_ratio: f32,
) -> Vec<(WindowId, TileRect)> {
    let n = windows.len();
    if n == 0 {
        return Vec::new();
    }

    let inner = TileRect {
        left: area.left + outer_gap,
        top: area.top + outer_gap,
        right: (area.right - outer_gap).max(area.left + outer_gap + 100),
        bottom: (area.bottom - outer_gap).max(area.top + outer_gap + 100),
    };

    if n == 1 {
        return vec![(windows[0], inner)];
    }

    let ratio = master_ratio.clamp(0.35, 0.80);
    let usable_w = (inner.width() - inner_gap).max(200);
    let master_w = (usable_w as f32 * ratio).round() as i32;

    let mut out = Vec::with_capacity(n);

    // Master slot on the left
    out.push((
        windows[0],
        TileRect {
            left: inner.left,
            top: inner.top,
            right: inner.left + master_w,
            bottom: inner.bottom,
        },
    ));

    // Stack slots on the right
    let stack_left = inner.left + master_w + inner_gap;
    let stack_count = (n - 1) as i32;
    let total_stack_gaps = inner_gap * (stack_count - 1);
    let each_h = ((inner.height() - total_stack_gaps) / stack_count).max(80);

    for (i, &win_id) in windows.iter().skip(1).enumerate() {
        let idx = i as i32;
        let top = inner.top + idx * (each_h + inner_gap);
        let bottom = if i == n - 2 {
            inner.bottom
        } else {
            top + each_h
        };
        out.push((
            win_id,
            TileRect {
                left: stack_left,
                top,
                right: inner.right,
                bottom,
            },
        ));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_stack_tiles_three_windows_without_overlap() {
        let area = TileRect {
            left: 0,
            top: 35,
            right: 1920,
            bottom: 1000,
        };
        let layout = compute_master_stack_layout(area, &[1, 2, 3], 10, 8, 0.55);
        assert_eq!(layout.len(), 3);

        let r0 = layout[0].1;
        let r1 = layout[1].1;
        let r2 = layout[2].1;

        // Exact outer & inner gaps preserved
        assert_eq!(r0.left, 10);
        assert_eq!(r0.top, 45);
        assert_eq!(r1.left - r0.right, 8);
        assert_eq!(r2.top - r1.bottom, 8);
        assert_eq!(r2.right, 1910);
        assert_eq!(r2.bottom, 990);
    }
}
