//! Keeps diff ribbons tied to the text of their windows while the windows scroll.
//!
//! The plugin measures ribbon rows for the scroll position it sees at that moment. A window
//! may scroll again before or after the message arrives, for example when diff mode lines up
//! the other window. Each window therefore keeps a running count of the rows it scrolled, and
//! every ribbon end moves by what its window scrolled since the plugin measured it.

use std::collections::HashMap;
use std::collections::VecDeque;

use crate::bridge::DiffRibbon;
use crate::bridge::DiffRibbonPair;

/// Scroll positions kept per window, enough to place a message that arrives a little late.
const HISTORY_LENGTH: usize = 32;

/// Rows a window scrolled since it opened, and which first line it showed at each count.
#[derive(Default)]
struct ScrollHistory {
    total: f64,
    /// Oldest first, as `(first line, total)`.
    recent: VecDeque<(u64, f64)>,
}

impl ScrollHistory {
    fn record(&mut self, topline: u64, scroll_delta: f64) {
        self.total += scroll_delta;
        if self.recent.back().is_some_and(|&(line, total)| line == topline && total == self.total) {
            return;
        }

        self.recent.push_back((topline, self.total));
        if self.recent.len() > HISTORY_LENGTH {
            self.recent.pop_front();
        }
    }

    /// Total when the window last showed `topline` first. Unknown lines count as now, so the
    /// rows are used as they are.
    fn total_at(&self, topline: u64) -> f64 {
        self.recent
            .iter()
            .rev()
            .find(|(line, _)| *line == topline)
            .map_or(self.total, |&(_, total)| total)
    }
}

/// A pair keyed by grids, with the scroll total of each window its rows belong to.
struct AnchoredPair {
    pair: DiffRibbonPair,
    left_anchor: f64,
    right_anchor: f64,
}

#[derive(Default)]
pub struct DiffRibbonTracker {
    /// The latest message, waiting for the next flush.
    pending: Option<Vec<DiffRibbonPair>>,
    pairs: Vec<AnchoredPair>,
    scrolls: HashMap<u64, ScrollHistory>,
    /// What the renderer has, so unchanged ribbons are not sent again.
    sent: Vec<DiffRibbonPair>,
}

impl DiffRibbonTracker {
    pub fn receive(&mut self, pairs: Vec<DiffRibbonPair>) { self.pending = Some(pairs); }

    /// Remember where a grid scrolled. Neovim sends its first line zero based.
    pub fn record_viewport(&mut self, grid: u64, top_line: f64, scroll_delta: Option<f64>) {
        let topline = top_line as u64 + 1;
        self.scrolls.entry(grid).or_default().record(topline, scroll_delta.unwrap_or(0.0));
    }

    pub fn forget_grid(&mut self, grid: u64) { self.scrolls.remove(&grid); }

    /// Whether a flush may have ribbons to send, so the caller can skip looking up grids.
    pub fn is_idle(&self) -> bool {
        self.pending.is_none() && self.pairs.is_empty() && self.sent.is_empty()
    }

    /// Ribbons for the renderer at this flush, moved by what each window scrolled, or nothing
    /// when the renderer already has them. `grids` maps Neovim windows to their grids.
    pub fn flush(&mut self, grids: &HashMap<u64, u64>) -> Option<Vec<DiffRibbonPair>> {
        if let Some(pairs) = self.pending.take() {
            self.pairs = pairs.into_iter().filter_map(|pair| self.anchor(pair, grids)).collect();
        }

        let current: Vec<_> = self.pairs.iter().map(|anchored| self.shifted(anchored)).collect();
        if current == self.sent {
            return None;
        }

        self.sent = current.clone();
        Some(current)
    }

    /// Swap window ids for grid ids and note the scroll total the rows belong to. A pair whose
    /// windows have no grid cannot be placed on screen, so it is dropped.
    fn anchor(&self, pair: DiffRibbonPair, grids: &HashMap<u64, u64>) -> Option<AnchoredPair> {
        let left = *grids.get(&pair.left)?;
        let right = *grids.get(&pair.right)?;

        Some(AnchoredPair {
            left_anchor: self.total_at(left, pair.left_topline),
            right_anchor: self.total_at(right, pair.right_topline),
            pair: DiffRibbonPair { left, right, ..pair },
        })
    }

    fn total_at(&self, grid: u64, topline: u64) -> f64 {
        self.scrolls.get(&grid).map_or(0.0, |history| history.total_at(topline))
    }

    fn total(&self, grid: u64) -> f64 {
        self.scrolls.get(&grid).map_or(0.0, |history| history.total)
    }

    /// Scrolling down moves the text up, so rows shrink by the rows scrolled since the anchor.
    fn shifted(&self, anchored: &AnchoredPair) -> DiffRibbonPair {
        let pair = &anchored.pair;
        let left = (self.total(pair.left) - anchored.left_anchor) as f32;
        let right = (self.total(pair.right) - anchored.right_anchor) as f32;

        let ribbons = pair
            .ribbons
            .iter()
            .map(|ribbon| DiffRibbon {
                left_top: ribbon.left_top - left,
                left_bottom: ribbon.left_bottom - left,
                right_top: ribbon.right_top - right,
                right_bottom: ribbon.right_bottom - right,
                ..ribbon.clone()
            })
            .collect();

        DiffRibbonPair { ribbons, ..pair.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT_WINDOW: u64 = 1000;
    const RIGHT_WINDOW: u64 = 1001;
    const LEFT_GRID: u64 = 4;
    const RIGHT_GRID: u64 = 5;

    fn grids() -> HashMap<u64, u64> {
        HashMap::from([(LEFT_WINDOW, LEFT_GRID), (RIGHT_WINDOW, RIGHT_GRID)])
    }

    fn message(left_topline: u64, right_topline: u64, row: f32) -> Vec<DiffRibbonPair> {
        vec![DiffRibbonPair {
            left: LEFT_WINDOW,
            right: RIGHT_WINDOW,
            left_topline,
            right_topline,
            columns: 4,
            opacity: 1.0,
            zindex: 45,
            ribbons: vec![DiffRibbon {
                color: 0,
                left_top: row,
                left_bottom: row + 1.0,
                right_top: row,
                right_bottom: row + 1.0,
            }],
        }]
    }

    fn rows(pairs: &[DiffRibbonPair]) -> (f32, f32) {
        (pairs[0].ribbons[0].left_top, pairs[0].ribbons[0].right_top)
    }

    #[test]
    fn rows_follow_scrolls_that_happen_after_the_message() {
        let mut tracker = DiffRibbonTracker::default();
        tracker.record_viewport(LEFT_GRID, 0.0, None);
        tracker.record_viewport(RIGHT_GRID, 0.0, None);
        tracker.receive(message(1, 1, 10.0));
        assert_eq!(rows(&tracker.flush(&grids()).unwrap()), (10.0, 10.0));

        // Diff mode lines up the left window three rows lower, with no new message yet.
        tracker.record_viewport(LEFT_GRID, 3.0, Some(3.0));
        assert_eq!(rows(&tracker.flush(&grids()).unwrap()), (7.0, 10.0));

        // Nothing moved, so the renderer already has the right rows.
        assert_eq!(tracker.flush(&grids()), None);
    }

    #[test]
    fn late_message_is_moved_to_the_current_scroll() {
        let mut tracker = DiffRibbonTracker::default();
        tracker.record_viewport(LEFT_GRID, 0.0, None);
        tracker.record_viewport(RIGHT_GRID, 0.0, None);
        tracker.record_viewport(LEFT_GRID, 5.0, Some(5.0));

        // Measured while the left window still showed line 1.
        tracker.receive(message(1, 1, 10.0));
        assert_eq!(rows(&tracker.flush(&grids()).unwrap()), (5.0, 10.0));
    }
}
