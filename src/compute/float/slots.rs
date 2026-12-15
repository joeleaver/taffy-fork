//! Finding room beside the floats: the height that clears them, and the slots that in-flow
//! content ([`ContentSlot`]) and boxes that establish a formatting context ([`BfcSlot`]) are
//! laid out into.

use super::{BfcSlot, ContentSlot, FloatContext};
use crate::{Clear, Direction};

impl FloatContext {
    /// Get the end segment of the last float on side(s) specified by the clear parameter (if any)
    ///
    /// Returns `None` if no float has been placed on the relevant side(s)
    fn cleared_segment(&self, clear: Clear) -> Option<usize> {
        let left_end = self.last_placed_floats[0].end;
        let right_end = self.last_placed_floats[1].end;
        match clear {
            Clear::Left if left_end > 0 => Some(left_end),
            Clear::Right if right_end > 0 => Some(right_end),
            Clear::Both if left_end > 0 || right_end > 0 => Some(left_end.max(right_end)),
            _ => None,
        }
    }

    /// Get the bottom of lowest relevant float for the specific clear property
    pub fn cleared_threshold(&self, clear: Clear) -> Option<f32> {
        match clear {
            Clear::Left => self.clear_bottoms[0],
            Clear::Right => self.clear_bottoms[1],
            Clear::Both => match self.clear_bottoms {
                [Some(l), Some(r)] => Some(l.max(r)),
                [l, r] => l.or(r),
            },
            Clear::None => None,
        }
    }

    /// Search for a space suitable for laying out non-floated content into
    pub fn find_content_slot(
        &self,
        min_y: f32,
        containing_block_insets: [f32; 2],
        clear: Clear,
        after: Option<usize>,
    ) -> ContentSlot {
        if !self.has_active_floats(min_y) {
            return ContentSlot {
                segment_id: None,
                x: containing_block_insets[0],
                y: min_y,
                width: self.available_width - containing_block_insets[0] - containing_block_insets[1],
                height: f32::INFINITY,
            };
        }

        // Clearance clears past the bottom of floats on the relevant side, including
        // zero-sized floats which occupy no segment
        let min_y = min_y.max(self.cleared_threshold(clear).unwrap_or(f32::NEG_INFINITY));

        // The min starting segment index
        let at_least = after.map(|idx| idx + 1).unwrap_or(0);
        let hwm = at_least.max(self.cleared_segment(clear).map(|idx| idx + 1).unwrap_or(0));

        let start_idx = self
            .segments
            .get(hwm..)
            .and_then(|segments| segments.iter().position(|segment| segment.y.end > min_y).map(|idx| idx + hwm));
        let start_idx = start_idx.unwrap_or(self.segments.len());
        let segment = self.segments.get(start_idx);
        match segment {
            Some(segment) => {
                let inset_left = segment.insets[0].max(containing_block_insets[0]);
                let inset_right = segment.insets[1].max(containing_block_insets[1]);
                let y = segment.y.start.max(min_y);
                ContentSlot {
                    segment_id: Some(start_idx),
                    x: inset_left,
                    y,
                    width: self.available_width - inset_left - inset_right,
                    height: segment.y.end - y,
                }
            }
            None => ContentSlot {
                segment_id: None,
                x: containing_block_insets[0],
                y: min_y,
                width: self.available_width - containing_block_insets[0] - containing_block_insets[1],
                height: f32::INFINITY,
            },
        }
    }

    /// Search for a space suitable for laying out a box that establishes an independent
    /// formatting context (whose border box must not overlap floats).
    ///
    /// The box's margins are resolved against the containing block's content edges. When there
    /// are floats beside the box:
    ///
    ///   - The leading margin (in flow direction) positions the border box's leading edge, but
    ///     may be partially or fully "absorbed" by a float on the leading side (the border edge
    ///     is the further-in of the float edge and the margin-inset containing block edge), and
    ///     a negative leading margin does not move the border edge past the float edge. When no
    ///     float intrudes on the leading side the margin applies as usual, and a negative margin
    ///     may move the border edge outside the containing block.
    ///   - The trailing margin is subtracted from the width an auto width resolves to (except
    ///     for any part of it that overlaps a float on the trailing side). When a float intrudes
    ///     on the trailing side, the trailing margin does not affect whether a box of a given
    ///     width fits in the slot: the trailing margin may overflow the containing block edge.
    ///     When no float intrudes on the trailing side the margin applies as usual, and a
    ///     negative margin lets the border box extend outside the containing block.
    ///
    /// When there are no floats beside the box, its (possibly negative) margins apply as usual.
    pub fn find_bfc_slot(
        &self,
        min_y: f32,
        containing_block_insets: [f32; 2],
        margins: [f32; 2],
        direction: Direction,
        clear: Clear,
        after: Option<usize>,
    ) -> BfcSlot {
        let margin_insets = [containing_block_insets[0] + margins[0], containing_block_insets[1] + margins[1]];
        let no_float_width = self.available_width - margin_insets[0] - margin_insets[1];
        let no_float_slot = BfcSlot {
            segment_id: None,
            x: margin_insets[0],
            y: min_y,
            border_width: no_float_width,
            stretch_width: no_float_width,
        };

        if !self.has_active_floats(min_y) {
            return no_float_slot;
        }

        // Clearance clears past the bottom of floats on the relevant side, including
        // zero-sized floats which occupy no segment
        let min_y = min_y.max(self.cleared_threshold(clear).unwrap_or(f32::NEG_INFINITY));

        // The min starting segment index
        let at_least = after.map(|idx| idx + 1).unwrap_or(0);
        let hwm = at_least.max(self.cleared_segment(clear).map(|idx| idx + 1).unwrap_or(0));

        let start_idx = self
            .segments
            .get(hwm..)
            .and_then(|segments| segments.iter().position(|segment| segment.y.end > min_y).map(|idx| idx + hwm));
        let start_idx = start_idx.unwrap_or(self.segments.len());
        match self.segments.get(start_idx) {
            Some(segment) => {
                let lead = match direction {
                    Direction::Ltr => 0,
                    Direction::Rtl => 1,
                };
                let trail = 1 - lead;
                let has_lead_float = segment.has_float[lead];
                let has_trail_float = segment.has_float[trail];
                let mut fit_insets = [0.0; 2];
                let mut stretch_insets = [0.0; 2];
                fit_insets[lead] =
                    if has_lead_float { segment.insets[lead].max(margin_insets[lead]) } else { margin_insets[lead] };
                stretch_insets[lead] = fit_insets[lead];
                fit_insets[trail] = if has_trail_float {
                    segment.insets[trail].max(containing_block_insets[trail])
                } else {
                    // A positive trailing margin may overflow the containing block edge (it does
                    // not affect fit), but a negative one widens the space for the border box
                    margin_insets[trail].min(containing_block_insets[trail])
                };
                stretch_insets[trail] = if has_trail_float {
                    segment.insets[trail].max(margin_insets[trail])
                } else {
                    margin_insets[trail]
                };
                BfcSlot {
                    segment_id: Some(start_idx),
                    x: fit_insets[0],
                    y: segment.y.start.max(min_y),
                    border_width: self.available_width - fit_insets[0] - fit_insets[1],
                    stretch_width: self.available_width - stretch_insets[0] - stretch_insets[1],
                }
            }
            // Below all floats
            None => BfcSlot {
                y: self.segments.last().map(|segment| segment.y.end).unwrap_or(min_y).max(min_y),
                ..no_float_slot
            },
        }
    }
}
