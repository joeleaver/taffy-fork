//! The block formatting context and each block's context within it, which carry the floats
//! of the formatting context from block to block.
//!
//! RINCH (#3177): moved out of `block.rs`, unchanged but for the visibility of the items the
//! block layout's own modules use, when that file was split by responsibility.
#[cfg(feature = "float_layout")]
use crate::compute::float::{BfcSlot, ContentSlot, FloatContext};
use crate::geometry::{Point, Size};
#[cfg(feature = "float_layout")]
use crate::tree::NodeId;
#[cfg(feature = "float_layout")]
use crate::util::sys::Vec;
#[cfg(feature = "float_layout")]
use crate::Direction;
#[cfg(feature = "float_layout")]
use crate::{Clear, FloatDirection};

/// Context for positioning Block and Float boxes within a Block Formatting Context
pub struct BlockFormattingContext {
    /// The float positioning context that handles positioning floats within this Block Formatting Context
    #[cfg(feature = "float_layout")]
    pub(super) float_context: FloatContext,
}

impl Default for BlockFormattingContext {
    fn default() -> Self {
        Self {
            #[cfg(feature = "float_layout")]
            float_context: FloatContext::new(),
        }
    }
}

impl BlockFormattingContext {
    /// Create a new `BlockFormattingContext` with the specified width constraint
    pub fn new() -> Self {
        Default::default()
    }

    /// Create an initial `BlockContext` for this `BlockFormattingContext`
    pub fn root_block_context(&mut self) -> BlockContext<'_> {
        BlockContext {
            bfc: self,
            y_offset: 0.0,
            insets: [0.0, 0.0],
            content_box_insets: [0.0, 0.0],
            float_content_contribution: f32::NEG_INFINITY,
            is_root: true,
            #[cfg(feature = "float_layout")]
            adjoining_floats: [false, false],
            #[cfg(feature = "float_layout")]
            top_adjoining_floats: None,
            #[cfg(feature = "float_layout")]
            pending_floats: Vec::new(),
            #[cfg(feature = "float_layout")]
            intrinsic: false,
        }
    }

    /// A context that hands the leaf right after `floats` those floats, sized, for a question
    /// about the leaf's intrinsic width ([`BlockContext::is_intrinsic`])
    #[cfg(feature = "float_layout")]
    pub(super) fn intrinsic_block_context(&mut self, floats: Vec<PendingFloat>) -> BlockContext<'_> {
        let mut ctx = self.root_block_context();
        ctx.pending_floats = floats;
        ctx.intrinsic = true;
        ctx
    }
}

/// Context for each individual Block within a Block Formatting Context
///
/// Contains a mutable reference to the BlockFormattingContext + block-specific data
pub struct BlockContext<'bfc> {
    /// A mutable reference to the root BlockFormatttingContext that this BlockContext belongs to
    pub(super) bfc: &'bfc mut BlockFormattingContext,
    /// The y-offset of the border-top of the block node, relative to the to the border-top of the
    /// root node of the Block Formatting Context it belongs to.
    pub(super) y_offset: f32,
    /// The x-inset of the border-box in from each side of the block node, relative to the root node of the Block Formatting Context it belongs to.
    pub(super) insets: [f32; 2],
    /// The x-insets of the content box
    pub(super) content_box_insets: [f32; 2],
    /// The height that floats take up in the element (`f32::NEG_INFINITY` if the element's
    /// subtree does not contain any floats)
    pub(super) float_content_contribution: f32,
    /// Whether the node is the root of the Block Formatting Context is belongs to.
    pub(super) is_root: bool,
    /// Whether a float has been placed (on each side) whose position adjoins the current
    /// margin-collapse strut of this block (i.e. whose final position can still be moved by
    /// margins that collapse into that strut). Such floats force clearance on cleared elements
    /// whose margins adjoin the same strut.
    #[cfg(feature = "float_layout")]
    pub(super) adjoining_floats: [bool; 2],
    /// The value of `adjoining_floats` frozen at the first point at which in-flow content was
    /// committed within this block (resolving the position of the block's top margin strut).
    /// `None` if no in-flow content has been committed yet.
    #[cfg(feature = "float_layout")]
    pub(super) top_adjoining_floats: Option<[bool; 2]>,
    /// Floats sized but not yet placed, handed to this block (a leaf) to place
    /// itself: see [`PendingFloat`].
    #[cfg(feature = "float_layout")]
    pub(super) pending_floats: Vec<PendingFloat>,
    /// Whether this context only carries the pending floats of a leaf asked its intrinsic
    /// width ([`BlockContext::is_intrinsic`]): nothing is placed in it
    #[cfg(feature = "float_layout")]
    pub(super) intrinsic: bool,
}

/// A float that its container sized but left for the leaf right after it to
/// place, at the height the leaf chooses: an inline formatting context places
/// a float at the top of the line it stands in (CSS 2.2 §9.5.1), which only
/// the line breaker knows. Handed over only when the tree opts in
/// ([`crate::LayoutBlockContainer::leaves_place_preceding_floats`]); one the
/// leaf leaves unplaced is placed after it, at the leaf's top.
#[cfg(feature = "float_layout")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingFloat {
    /// The floated box
    pub node_id: NodeId,
    /// Its margin box
    pub size: Size<f32>,
    /// Which side it floats to
    pub direction: FloatDirection,
    /// Its `clear`
    pub clear: Clear,
    /// Where the leaf placed its margin box, in the leaf's coordinates
    pub(super) placed: Option<Point<f32>>,
}

#[cfg(feature = "float_layout")]
impl PendingFloat {
    /// Where the leaf placed the float's margin box, if it has
    pub fn placed(&self) -> Option<Point<f32>> {
        self.placed
    }
}

impl BlockContext<'_> {
    /// Create a sub-`BlockContext` for a child block node
    pub fn sub_context(&mut self, additional_y_offset: f32, insets: [f32; 2]) -> BlockContext<'_> {
        let insets = [self.insets[0] + insets[0], self.insets[1] + insets[1]];
        BlockContext {
            bfc: self.bfc,
            y_offset: self.y_offset + additional_y_offset,
            insets,
            content_box_insets: insets,
            float_content_contribution: f32::NEG_INFINITY,
            is_root: false,
            // Floats adjoining the parent's current strut also adjoin this block's top strut
            // (if this block's top margin collapses with its first child's, which is checked separately)
            #[cfg(feature = "float_layout")]
            adjoining_floats: self.adjoining_floats,
            #[cfg(feature = "float_layout")]
            top_adjoining_floats: None,
            #[cfg(feature = "float_layout")]
            pending_floats: Vec::new(),
            #[cfg(feature = "float_layout")]
            intrinsic: false,
        }
    }

    /// Returns whether this block is the root block of it's Block Formatting Context
    pub fn is_bfc_root(&self) -> bool {
        self.is_root
    }
}

#[cfg(feature = "float_layout")]
impl BlockContext<'_> {
    /// Set the width of the overall Block Formatting Context. This is used to resolve positions
    /// that are relative to the right of the context such as right-floated boxes.
    ///
    /// Sub-blocks within a Block Formatting Context should use the `Self::sub_context` method to create
    /// a sub-`BlockContext` with `insets` instead.
    pub fn set_width(&mut self, available_width: f32) {
        self.bfc.float_context.set_width(available_width);
    }

    /// Set the x-axis content-box insets of the `BlockContext`. These are the difference between the border-box
    /// and the content-box of the box (padding + border + scrollbar_gutter).
    pub fn apply_content_box_inset(&mut self, content_box_x_insets: [f32; 2]) {
        self.content_box_insets[0] = self.insets[0] + content_box_x_insets[0];
        self.content_box_insets[1] = self.insets[1] + content_box_x_insets[1];
    }

    /// Whether the float context contains any floats
    #[inline(always)]
    pub fn has_floats(&self) -> bool {
        self.bfc.float_context.has_floats()
    }

    /// Whether the float context contains any floats that extend to or below min_y
    #[inline(always)]
    pub fn has_active_floats(&self, min_y: f32) -> bool {
        self.bfc.float_context.has_active_floats(min_y + self.y_offset)
    }

    /// Position a floated box with the context
    pub fn place_floated_box(
        &mut self,
        floated_box: Size<f32>,
        min_y: f32,
        direction: FloatDirection,
        clear: Clear,
        adjoins_unresolved_strut: bool,
    ) -> Point<f32> {
        if adjoins_unresolved_strut {
            self.adjoining_floats[direction as usize] = true;
        }
        let mut pos = self.bfc.float_context.place_floated_box(
            floated_box,
            min_y + self.y_offset,
            self.content_box_insets,
            direction,
            clear,
        );
        pos.y -= self.y_offset;
        pos.x -= self.insets[0];

        self.float_content_contribution = self.float_content_contribution.max(pos.y + floated_box.height);

        pos
    }

    /// Search a space suitable for laying out non-floated content into
    pub fn find_content_slot(&self, min_y: f32, clear: Clear, after: Option<usize>) -> ContentSlot {
        let mut slot =
            self.bfc.float_context.find_content_slot(min_y + self.y_offset, self.content_box_insets, clear, after);
        slot.y -= self.y_offset;
        slot.x -= self.insets[0];
        slot
    }

    /// The floats the container sized and left for this block to place (see [`PendingFloat`]),
    /// in source order
    pub fn pending_floats(&self) -> &[PendingFloat] {
        &self.pending_floats
    }

    /// Whether the leaf is asked only its intrinsic width (RINCH). Its container measures the
    /// leaf beside the floats right before it ([`Self::pending_floats`], which it left for the
    /// leaf to place): an inline formatting context's floats share its lines (CSS 2.2 §9.5), so
    /// at max-content each line is as wide as its content and the floats that stand in it
    /// (Blink's `NGInlineNode::ComputeMinMaxSizes`). Nothing is placed in such a context: the
    /// leaf answers the widest line with its floats, as it would lay the lines out at the width
    /// it is offered.
    pub fn is_intrinsic(&self) -> bool {
        self.intrinsic
    }

    /// Place pending float `index` as high as it fits at or below `min_y` (this block's
    /// coordinates, like [`Self::place_floated_box`]'s) and return its margin box's position.
    /// A float already placed keeps its first position.
    pub fn place_pending_float(&mut self, index: usize, min_y: f32) -> Point<f32> {
        let float = self.pending_floats[index];
        if let Some(at) = float.placed {
            return at;
        }
        let at = self.place_floated_box(float.size, min_y, float.direction, float.clear, false);
        self.pending_floats[index].placed = Some(at);
        at
    }

    /// Search for a space suitable for laying out a box that establishes an independent
    /// formatting context (whose border box must not overlap floats)
    pub fn find_bfc_slot(
        &self,
        min_y: f32,
        margins: [f32; 2],
        direction: Direction,
        clear: Clear,
        after: Option<usize>,
    ) -> BfcSlot {
        let mut slot = self.bfc.float_context.find_bfc_slot(
            min_y + self.y_offset,
            self.content_box_insets,
            margins,
            direction,
            clear,
            after,
        );
        slot.y -= self.y_offset;
        slot.x -= self.insets[0];
        slot
    }

    /// Get the bottom of lowest relevant float for the specific clear property
    pub fn cleared_threshold(&self, clear: Clear) -> Option<f32> {
        self.bfc.float_context.cleared_threshold(clear).map(|threshold| threshold - self.y_offset)
    }

    /// Whether a float that is adjoining the current margin-collapse strut has been placed
    /// on the side(s) relevant to the passed clear property
    pub fn has_adjoining_float(&self, clear: Clear) -> bool {
        match clear {
            Clear::Left => self.adjoining_floats[0],
            Clear::Right => self.adjoining_floats[1],
            Clear::Both => self.adjoining_floats[0] || self.adjoining_floats[1],
            Clear::None => false,
        }
    }

    /// Merge adjoining float flags propagated from a child block into this block's flags
    pub(super) fn merge_adjoining_floats(&mut self, flags: [bool; 2]) {
        self.adjoining_floats[0] |= flags[0];
        self.adjoining_floats[1] |= flags[1];
    }

    /// Record that in-flow content has been committed within this block, resolving the position of
    /// the current margin-collapse strut. Floats placed before this point no longer adjoin the
    /// current strut. The flags for the block's top strut are frozen at the first commit.
    pub(super) fn commit_strut(&mut self) {
        if self.top_adjoining_floats.is_none() {
            self.top_adjoining_floats = Some(self.adjoining_floats);
        }
        self.adjoining_floats = [false, false];
    }

    /// The adjoining float flags for this block's top margin strut: floats placed while the
    /// position of the block's top strut was still unresolved
    pub(super) fn top_adjoining_floats(&self) -> [bool; 2] {
        self.top_adjoining_floats.unwrap_or(self.adjoining_floats)
    }

    /// Update the height that descendent floats with the height that floats consume
    /// within a particular child
    pub(super) fn add_child_floated_content_height_contribution(&mut self, child_contribution: f32) {
        self.float_content_contribution = self.float_content_contribution.max(child_contribution);
    }

    /// Returns the height that descendent floats consume
    pub fn floated_content_height_contribution(&self) -> f32 {
        self.float_content_contribution
    }

    /// RINCH: whether the block this context was handed to placed floats in it, itself or
    /// through its descendants in the same formatting context (`Cache::places_floats`)
    pub fn has_placed_floats(&self) -> bool {
        self.float_content_contribution > f32::NEG_INFINITY
    }
}

#[cfg(not(feature = "float_layout"))]
impl BlockContext<'_> {
    #[inline(always)]
    /// Returns the height that descendent floats consume (always 0.0 when the float feature is disabled)
    pub(super) fn float_content_contribution(&self) -> f32 {
        0.0
    }
}
