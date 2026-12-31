//! Computes the [flexbox](https://css-tricks.com/snippets/css/a-guide-to-flexbox/) layout algorithm on [`TaffyTree`](crate::TaffyTree) according to the [spec](https://www.w3.org/TR/css-flexbox-1/)
use crate::geometry::{Line, Point, Rect, Size};
use crate::style::{AlignContent, AlignItems, AlignSelf, AvailableSpace, Contain, JustifyContent, Overflow};
use crate::style::{CoreStyle, FlexDirection, FlexboxContainerStyle};
use crate::style_helpers::TaffyMaxContent;
use crate::tree::{Baselines, Layout, LayoutInput, LayoutOutput, RunMode, SizingMode};
use crate::tree::{LayoutFlexboxContainer, LayoutPartialTreeExt, NodeId};
use crate::util::debug::debug_log;
use crate::util::sys::{f32_max, Vec};
use crate::util::{MaybeMath, MaybeResolve};
use crate::{BoxGenerationMode, Dimension, Direction};

mod absolute;
mod alignment;
#[cfg(feature = "flexbox_balance")]
mod balance;
mod base_size;
mod container;
mod cross_size;
mod final_layout;
mod flexible_lengths;
mod lines;
mod main_size;
mod setup;
mod static_edge;
use absolute::perform_absolute_layout_on_absolute_children;
use alignment::{
    align_flex_lines_per_align_content, determine_container_cross_size, distribute_remaining_free_space,
    resolve_cross_axis_auto_margins,
};
use base_size::determine_flex_base_size;
use cross_size::{
    calculate_children_base_lines, calculate_cross_size, determine_hypothetical_cross_size, determine_used_cross_size,
    handle_align_content_stretch,
};
use final_layout::final_layout_pass;
use flexible_lengths::{item_known_dimension_definiteness, resolve_flexible_lengths};
#[cfg(feature = "flexbox_balance")]
use lines::collect_balanced_flex_lines;
use lines::collect_flex_lines;
use main_size::determine_container_main_size;
use setup::{
    compute_constants, determine_available_space, generate_anonymous_flex_items, horizontal_cross_less_margins,
};

/// The intermediate results of a flexbox calculation for a single item
struct FlexItem {
    /// The identifier for the associated node
    node: NodeId,

    /// The order of the node relative to it's siblings
    order: u32,

    /// The base size of this item
    size: Size<Option<f32>>,
    /// RINCH (#1561): the item's resolved preferred size before the aspect ratio is applied to
    /// it: a min/max constraint goes through the ratio only into an axis that is `None` here
    /// ([`Size::maybe_transfer_aspect_ratio`]).
    preferred_size: Size<Option<f32>>,
    /// The raw size style of this item. Used to detect and resolve sizing
    /// keywords (`min-content`, `max-content`, `fit-content`, `fit-content(...)`, and `stretch`)
    size_style: Size<Dimension>,
    /// RINCH: whether the item is a compressible replaced element (a picture)
    is_replaced: bool,
    /// RINCH: whether the item is a compressible replaced element in the horizontal axis: a
    /// replaced element whose `width` or `max-width` is a percentage (css-sizing-3 §5.2.2)
    is_compressible: bool,
    /// RINCH (rinch #1275): whether a `min-*` or `max-*` of the item is a sizing keyword, which
    /// [`base_size`] (the main axis, and a column's cross axis) and [`cross_size`] (a row's
    /// cross axis) resolve into `min_size` and `max_size` once the item can be measured
    min_max_keywords: bool,
    /// The minimum allowable size of this item
    min_size: Size<Option<f32>>,
    /// The maximum allowable size of this item
    max_size: Size<Option<f32>>,
    /// RINCH (rinch #3944): whether the item's `flex-basis` is `content`: its preferred main size
    /// is then no part of its flex base size
    basis_is_content: bool,
    /// The aspect ratio of this item
    aspect_ratio: Option<f32>,
    /// What `box-sizing: content-box` adds to a size style: the item's padding and border, or
    /// nothing for `border-box`
    box_sizing_adjustment: Size<f32>,
    /// RINCH (#1562): `CoreStyle::ratio_height_is_content_floor` of this item
    ratio_height_is_content_floor: bool,
    /// RINCH: `FlexboxItemStyle::resolves_own_width` of this item: an automatic-layout table,
    /// never narrower than its columns' minimum (rinch #2328)
    resolves_own_width: bool,
    /// RINCH: the same for its cross size (a table in a row: stretched or measured)
    cross_is_outer: bool,
    /// RINCH: `FlexboxItemStyle::resolves_own_height`: a table, the one reader of those two
    resolves_own_height: bool,
    /// The cross-alignment of this item
    align_self: AlignSelf,

    /// The overflow style of the item
    overflow: Point<Overflow>,
    /// The contain style of the item
    contain: Contain,
    /// The width of the scrollbars (if it has any)
    scrollbar_width: f32,
    /// The flex shrink style of the item
    flex_shrink: f32,
    /// The flex grow style of the item
    flex_grow: f32,
    /// Whether the item's used flex basis is definite (rather than derived from the item's content)
    flex_basis_is_definite: bool,

    /// The minimum size of the item. This differs from min_size above because it also
    /// takes into account content based automatic minimum sizes
    resolved_minimum_main_size: f32,

    /// The final offset of this item
    inset: Rect<Option<f32>>,
    /// The margin of this item
    margin: Rect<f32>,
    /// Whether each margin is an auto margin or not
    margin_is_auto: Rect<bool>,
    /// The padding of this item
    padding: Rect<f32>,
    /// The border of this item
    border: Rect<f32>,

    /// The default size of this item
    flex_basis: f32,
    /// The default size of this item, minus padding and border
    inner_flex_basis: f32,
    /// The amount by which this item has deviated from its target size
    violation: f32,
    /// Is the size of this item locked
    frozen: bool,

    /// Either the max- or min- content flex fraction
    /// See https://www.w3.org/TR/css-flexbox-1/#intrinsic-main-sizes
    content_flex_fraction: f32,

    /// The proposed inner size of this item
    hypothetical_inner_size: Size<f32>,
    /// The proposed outer size of this item
    hypothetical_outer_size: Size<f32>,
    /// The size that this item wants to be
    target_size: Size<f32>,
    /// The size that this item wants to be, plus any padding and border
    outer_target_size: Size<f32>,

    /// The position of the bottom edge of this item
    baseline: f32,

    /// A temporary value for the main offset
    ///
    /// Offset is the relative position from the item's natural flow position based on
    /// relative position values, alignment, and justification. Does not include margin/padding/border.
    offset_main: f32,
    /// A temporary value for the cross offset
    ///
    /// Offset is the relative position from the item's natural flow position based on
    /// relative position values, alignment, and justification. Does not include margin/padding/border.
    offset_cross: f32,
}

impl FlexItem {
    /// RINCH (rinch #3944): the main size `cross` gives through the item's aspect ratio, if it has
    /// one. The ratio is of the box `box-sizing` names (css-sizing-4 §5.1), so the padding and
    /// border of a `content-box` item are taken off before it and added after it; `cross` and the
    /// answer are border box sizes.
    fn main_through_ratio(&self, dir: FlexDirection, cross: f32) -> Option<f32> {
        let ratio = self.aspect_ratio?;
        let cross = f32_max(cross - self.box_sizing_adjustment.cross(dir), 0.0);
        Some(if dir.is_row() { cross * ratio } else { cross / ratio } + self.box_sizing_adjustment.main(dir))
    }

    /// RINCH (rinch #3944): the cross size `main` gives through the item's aspect ratio (see
    /// [`Self::main_through_ratio`])
    fn cross_through_ratio(&self, dir: FlexDirection, main: f32) -> Option<f32> {
        let ratio = self.aspect_ratio?;
        let main = f32_max(main - self.box_sizing_adjustment.main(dir), 0.0);
        Some(if dir.is_row() { main / ratio } else { main * ratio } + self.box_sizing_adjustment.cross(dir))
    }

    /// RINCH (rinch #3998): `content`, a main size found from the item's content, as the item's min
    /// and max cross sizes hold it through its aspect ratio (css-sizing-4 §5.1). It is a part of the
    /// content's size, whatever min or max main size the item has: in a 300px row beside 290px, an
    /// empty `aspect-ratio: 16/9; min-height: 50px; min-width: 0` item shrinks from 89 to 70
    /// (Chrome 159).
    #[inline(always)]
    fn hold_content_through_ratio(&self, dir: FlexDirection, content: f32) -> f32 {
        // Nearly every item has no ratio
        if self.aspect_ratio.is_none() {
            return content;
        }
        self.hold_through_ratio(dir, content)
    }

    /// `content` within the item's min and max cross sizes through its aspect ratio
    #[inline(never)]
    fn hold_through_ratio(&self, dir: FlexDirection, content: f32) -> f32 {
        let through_ratio =
            |limit: Size<Option<f32>>| limit.cross(dir).and_then(|cross| self.main_through_ratio(dir, cross));
        content.maybe_min(through_ratio(self.max_size)).maybe_max(through_ratio(self.min_size))
    }

    /// RINCH (rinch #3944): the item's min and max main size as they hold its contribution to its
    /// container's main size. In a row those of its height count through its aspect ratio
    /// (css-sizing-4 §5.1): Chrome 159 makes an absolute row of an empty
    /// `aspect-ratio: 16/9; min-height: 50px` item 89 wide.
    #[inline]
    fn main_limits(&self, dir: FlexDirection) -> (Option<f32>, Option<f32>) {
        if !dir.is_row() || self.aspect_ratio.is_none() {
            return (self.min_size.main(dir), self.max_size.main(dir));
        }
        let (min, max) = self.limits_through_ratio();
        (min.main(dir), max.main(dir))
    }

    /// RINCH (rinch #3944): the item's min and max sizes, each axis without one of its own taking the
    /// other's through the aspect ratio where its preferred size is `auto`
    /// (see [`Size::maybe_transfer_aspect_ratio`]). The ratio is of the `box-sizing` box
    /// ([`Self::main_through_ratio`]), and a transferred minimum is no more than the axis's own
    /// maximum: an `aspect-ratio: 16/9; min-height: 50px; max-width: 60px` item is 60 wide.
    #[inline]
    fn limits_through_ratio(&self) -> (Size<Option<f32>>, Size<Option<f32>>) {
        // Nearly every item has no ratio, and is asked this several times
        if self.aspect_ratio.is_none() {
            return (self.min_size, self.max_size);
        }
        self.limits_with_ratio()
    }

    /// [`Self::limits_through_ratio`] of an item that has an aspect ratio
    fn limits_with_ratio(&self) -> (Size<Option<f32>>, Size<Option<f32>>) {
        let transfer = |limit: Size<Option<f32>>| {
            let inner = Size {
                width: limit.width.map(|width| f32_max(width - self.box_sizing_adjustment.width, 0.0)),
                height: limit.height.map(|height| f32_max(height - self.box_sizing_adjustment.height, 0.0)),
            };
            inner
                .maybe_transfer_aspect_ratio(self.preferred_size, self.aspect_ratio)
                .maybe_add(self.box_sizing_adjustment)
        };
        let min = self.min_size.or(transfer(self.min_size).maybe_min(self.max_size));
        (min, self.max_size.or(transfer(self.max_size)))
    }

    /// RINCH (rinch #3944): whether the item is in a row and has a `width` that its flex base size
    /// leaves out, by `flex-basis: content`. Its contribution to the row's own size is still its
    /// outer min- or max-content contribution, which that `width` is (css-flexbox-1 §9.9.1 and
    /// §9.9.3): Chrome 159 makes a floated row around a `flex: 0 1 content; width: 150px` item of
    /// 480px content 150 wide, and one of `width: max-content` 480 at a min-content width. A
    /// column's height is that of its flexed items instead.
    fn basis_ignores_width(&self, dir: FlexDirection) -> bool {
        self.basis_is_content
            && dir.is_row()
            && (self.size.width.is_some() || {
                let width = self.size_style.width.into_raw();
                width.is_min_content() || width.is_max_content()
            })
    }

    /// Returns true if the item is a <https://www.w3.org/TR/css-overflow-3/#scroll-container>
    fn is_scroll_container(&self) -> bool {
        self.overflow.x.is_scroll_container() | self.overflow.y.is_scroll_container()
    }

    /// Returns true if the item participates in baseline alignment: it has `align-self: baseline`
    /// and neither of its cross-axis margins are `auto`.
    /// See <https://www.w3.org/TR/css-flexbox-1/#baseline-participation>
    fn participates_in_baseline_alignment(&self, dir: FlexDirection) -> bool {
        self.align_self == AlignSelf::BASELINE
            && !self.margin_is_auto.cross_start(dir)
            && !self.margin_is_auto.cross_end(dir)
    }
}

/// A line of [`FlexItem`] used for intermediate computation
struct FlexLine<'a> {
    /// The slice of items to iterate over during computation of this line
    items: &'a mut [FlexItem],
    /// The dimensions of the cross-axis
    cross_size: f32,
    /// The relative offset of the cross-axis
    offset_cross: f32,
}

/// Values that can be cached during the flexbox algorithm
struct AlgoConstants {
    /// The direction of the current segment being laid out
    dir: FlexDirection,
    /// The layout direction of the current segment being laid out
    layout_direction: Direction,
    /// Is this segment a row
    is_row: bool,
    /// Is this segment a column
    is_column: bool,
    /// Is wrapping enabled (in either direction)
    is_wrap: bool,
    /// Is the wrap direction inverted
    is_wrap_reverse: bool,
    /// Are items balanced across lines (`flex-wrap: balance`)?
    #[cfg(feature = "flexbox_balance")]
    is_balance: bool,
    /// The requested minimum number of lines (`flex-line-count`). `Some` for every
    /// multi-line container, `None` for `nowrap`.
    #[cfg(feature = "flexbox_balance")]
    line_count: Option<u16>,

    /// The item's min_size style
    min_size: Size<Option<f32>>,
    /// The item's max_size style
    max_size: Size<Option<f32>>,
    /// The margin of this section
    margin: Rect<f32>,
    /// The border of this section
    border: Rect<f32>,
    /// The space between the content box and the border box.
    /// This consists of padding + border + scrollbar_gutter.
    content_box_inset: Rect<f32>,
    /// The size reserved for scrollbar gutters in each axis
    scrollbar_gutter: Point<f32>,
    /// Whether the node being laid out is a scroll container
    #[cfg(feature = "content_size")]
    is_scroll_container: bool,
    /// The gap of this section
    gap: Size<f32>,
    /// The align_items property of this node
    align_items: AlignItems,
    /// The align_content property of this node
    align_content: AlignContent,
    /// The justify_content property of this node
    justify_content: Option<JustifyContent>,

    /// The border-box size of the node being laid out (if known)
    node_outer_size: Size<Option<f32>>,
    /// The content-box size of the node being laid out (if known)
    node_inner_size: Size<Option<f32>>,
    /// Whether the known main size of the node (if any) is definite. This is `false` when a parent
    /// imposes a main size on this node that is derived from the node's own content, in which case
    /// it is indefinite for the purposes of resolving percentage sizes of items and collecting items
    /// into flex lines. See <https://www.w3.org/TR/css-flexbox-1/#definite-sizes>.
    known_main_size_is_definite: bool,
    /// Whether the node has a known main size which is definite (as of the start of layout,
    /// before the main size is determined from the node's contents)
    has_definite_main_size: bool,
    /// Whether the node has a known cross size which is definite
    has_definite_cross_size: bool,
    /// RINCH (rinch #3998): the size the items' percentages resolve against: [`Self::node_inner_size`],
    /// but a row's height that is known and not definite is no part of it. An `auto` height, absolutely
    /// positioned row is laid out at the height it measured, and its items must be asked the same then
    /// as while it was measured.
    item_parent_size: Size<Option<f32>>,
    /// Whether the cross-axis space that non-stretched items are fit-content sized into is
    /// definite (either the node's cross size is definite, or the cross-axis available space is).
    /// A size resolved by fit-content sizing against definite available space is itself definite
    /// (see <https://www.w3.org/TR/css-sizing-3/#definite>).
    cross_axis_available_space_is_definite: bool,

    /// The size of the virtual container containing the flex items.
    container_size: Size<f32>,
    /// The size of the internal container
    inner_container_size: Size<f32>,
}

impl AlgoConstants {
    /// The parent size `child` is asked its height and laid out with: `item_parent_size`, but a table reads
    /// its `min-height: stretch` from this, which is of the height the row has, definite or not (Chrome 159:
    /// 60 in an absolutely positioned row of `min-height: 60px`). Its width does not depend on that.
    #[inline(always)]
    fn parent_size_of(&self, child: &FlexItem) -> Size<Option<f32>> {
        *if child.resolves_own_height { &self.node_inner_size } else { &self.item_parent_size }
    }

    /// Records the main size of the content box in the sizes the items are asked with
    #[inline]
    fn set_inner_main_size(&mut self, inner_main_size: f32) {
        self.node_inner_size.set_main(self.dir, Some(inner_main_size));
        self.item_parent_size.set_main(self.dir, Some(inner_main_size));
    }

    /// When a multi-line container requests a minimum number of lines (`flex-line-count`),
    /// definite cross-axis available space for measuring items is divided between the requested
    /// number of lines (after subtracting the cross-axis gaps between them).
    /// See <https://github.com/w3c/csswg-drafts/issues/13414>
    #[inline]
    fn divided_cross_space(&self, cross_available_space: f32) -> f32 {
        #[cfg(feature = "flexbox_balance")]
        if let Some(line_count) = self.line_count {
            if line_count > 1 {
                let line_count = line_count as f32;
                return (cross_available_space - (line_count - 1.0) * self.gap.cross(self.dir)) / line_count;
            }
        }
        cross_available_space
    }
}

/// Computes the layout of a box according to the flexbox algorithm
///
/// RINCH (#3177): this function and [`compute_preliminary`] are on the recursion path of every
/// nested flex container, so their frames are paid once per nesting level. Each is a thin spine
/// that keeps only what is live across the layouts of the items; the rest of its work is in
/// helpers that return before those layouts (in a debug build every local of a function has its
/// own stack slot).
#[inline(never)]
pub fn compute_flexbox_layout(
    tree: &mut impl LayoutFlexboxContainer,
    node: NodeId,
    inputs: LayoutInput,
) -> LayoutOutput {
    let sizing = match container::resolve_container_sizing(tree, node, inputs) {
        Ok(sizing) => sizing,
        Err(output) => return output,
    };

    let mut known_dimensions = sizing.known_dimensions;
    if sizing.width_from_content {
        known_dimensions.width = Some(container::width_from_content(tree, node, inputs));
    }

    let mut output = compute_preliminary(
        tree,
        node,
        LayoutInput { known_dimensions, known_dimensions_are_definite: sizing.known_dimensions_are_definite, ..inputs },
    );

    // Layout containment suppresses the box's baseline for baseline-alignment purposes
    if sizing.contain.suppresses_baseline() {
        output.baselines = Baselines::NONE;
    }

    output
}

/// Compute a preliminary size for an item
///
/// RINCH (#3177): a spine (see [`compute_flexbox_layout`]): the steps that lay out items are
/// called from here, and the steps between them are in helpers that return first.
fn compute_preliminary(tree: &mut impl LayoutFlexboxContainer, node: NodeId, inputs: LayoutInput) -> LayoutOutput {
    let LayoutInput { known_dimensions, run_mode, .. } = inputs;

    // Define some general constants we will need for the remainder of the algorithm.
    let mut constants = compute_constants(tree, node, &inputs);

    // 9. Flex Layout Algorithm

    // 9.1. Initial Setup

    // 1. Generate anonymous flex items as described in §4 Flex Items.
    debug_log!("generate_anonymous_flex_items");
    let mut flex_items = generate_anonymous_flex_items(tree, node, &constants);

    // 9.2. Line Length Determination

    // 2. Determine the available main and cross space for the flex items
    debug_log!("determine_available_space");
    let available_space = determine_available_space(known_dimensions, inputs.available_space, &constants);

    // 3. Determine the flex base size and hypothetical main size of each item.
    debug_log!("determine_flex_base_size");
    determine_flex_base_size(tree, &constants, available_space, &mut flex_items);

    #[cfg(feature = "debug")]
    for item in flex_items.iter() {
        debug_log!("item.flex_basis", item.flex_basis);
        debug_log!("item.inner_flex_basis", item.inner_flex_basis);
        debug_log!("item.hypothetical_outer_size", dbg:item.hypothetical_outer_size);
        debug_log!("item.hypothetical_inner_size", dbg:item.hypothetical_inner_size);
        debug_log!("item.resolved_minimum_main_size", dbg:item.resolved_minimum_main_size);
    }

    // 4. Determine the main size of the flex container
    // This has already been done as part of compute_constants. The inner size is exposed as constants.node_inner_size.

    // 9.3. Main Size Determination

    // 5. Collect flex items into flex lines.
    debug_log!("collect_flex_lines");
    let mut flex_lines = collect_lines(&constants, available_space, &mut flex_items);

    // If container size is undefined, determine the container's main size
    // and then re-resolve gaps based on newly determined size
    debug_log!("determine_container_main_size");
    if !use_known_main_size(&mut constants) {
        // Sets constants.container_size and constants.outer_container_size
        determine_container_main_size(tree, available_space, &mut flex_lines, &mut constants);
        after_container_main_size(tree, node, &mut constants);
    }

    // 6. Resolve the flexible lengths of all the flex items to find their used main size.
    debug_log!("resolve_flexible_lengths");
    resolve_flexible_lengths_of_lines(&mut flex_lines, &constants);

    // 9.4. Cross Size Determination

    // 7. Determine the hypothetical cross size of each item.
    debug_log!("determine_hypothetical_cross_size");
    for line in &mut flex_lines {
        determine_hypothetical_cross_size(tree, line, &constants, available_space);
    }

    // Calculate child baselines. This function is internally smart and only computes child baselines
    // if they are necessary.
    debug_log!("calculate_children_base_lines");
    calculate_children_base_lines(tree, known_dimensions, available_space, &mut flex_lines, &constants);

    // Steps 8 to 15: the cross sizes of the lines, the items and the container, and the
    // alignment of the items.
    let total_line_cross_size = cross_sizes_and_alignment(tree, known_dimensions, &mut flex_lines, &mut constants);

    // We have the container size.
    // If our caller does not care about performing layout we are done now.
    if run_mode == RunMode::ComputeSize {
        return LayoutOutput::from_outer_size(constants.container_size);
    }

    // 16. Align all flex lines per align-content.
    debug_log!("align_flex_lines_per_align_content");
    align_flex_lines_per_align_content(&mut flex_lines, &constants, total_line_cross_size);

    // Do a final layout pass and gather the resulting layouts
    debug_log!("final_layout_pass");
    let inflow_overflow_rect = final_layout_pass(tree, &mut flex_lines, &constants);

    // Before returning we perform absolute layout on all absolutely positioned children
    debug_log!("perform_absolute_layout_on_absolute_children");
    let absolute_overflow_rect = perform_absolute_layout_on_absolute_children(tree, node, &constants);

    debug_log!("hidden_layout");
    perform_hidden_layout_on_hidden_children(tree, node);

    container_layout_output(&flex_lines, &constants, inflow_overflow_rect.union(absolute_overflow_rect))
}

/// 5. Collect flex items into flex lines.
#[inline(never)]
fn collect_lines<'a>(
    constants: &AlgoConstants,
    available_space: Size<AvailableSpace>,
    flex_items: &'a mut Vec<FlexItem>,
) -> Vec<FlexLine<'a>> {
    #[cfg(feature = "flexbox_balance")]
    if constants.is_balance {
        return collect_balanced_flex_lines(constants, available_space, flex_items);
    }
    collect_flex_lines(constants, available_space, flex_items)
}

/// Uses the container's main size if it is known, and says whether it was.
#[inline(never)]
fn use_known_main_size(constants: &mut AlgoConstants) -> bool {
    let Some(inner_main_size) = constants.node_inner_size.main(constants.dir) else {
        return false;
    };
    let outer_main_size = inner_main_size + constants.content_box_inset.main_axis_sum(constants.dir);
    constants.inner_container_size.set_main(constants.dir, inner_main_size);
    constants.container_size.set_main(constants.dir, outer_main_size);
    true
}

/// Records the main size [`determine_container_main_size`] found as the node's size, and
/// re-resolves the main-axis gap against it.
#[inline(never)]
fn after_container_main_size(tree: &impl LayoutFlexboxContainer, node: NodeId, constants: &mut AlgoConstants) {
    constants.set_inner_main_size(constants.inner_container_size.main(constants.dir));
    constants.node_outer_size.set_main(constants.dir, Some(constants.container_size.main(constants.dir)));

    debug_log!("constants.node_outer_size", dbg:constants.node_outer_size);
    debug_log!("constants.node_inner_size", dbg:constants.node_inner_size);

    // Re-resolve percentage gaps
    let style = tree.get_flexbox_container_style(node);
    let inner_container_size = constants.inner_container_size.main(constants.dir);
    let new_gap = style
        .gap()
        .main(constants.dir)
        .maybe_resolve(inner_container_size, |val, basis| tree.calc(val, basis))
        .unwrap_or(0.0);
    constants.gap.set_main(constants.dir, new_gap);
}

/// 6. Resolve the flexible lengths of all the flex items to find their used main size.
#[inline(never)]
fn resolve_flexible_lengths_of_lines(flex_lines: &mut [FlexLine], constants: &AlgoConstants) {
    for line in flex_lines {
        resolve_flexible_lengths(line, constants);
    }
}

/// Steps 8 to 15 of the algorithm, which lay out no item: the cross size of each line and each
/// item, the main-axis alignment, the cross-axis auto margins and the container's cross size.
/// Returns the total cross size of the lines.
#[inline(never)]
fn cross_sizes_and_alignment(
    tree: &mut impl LayoutFlexboxContainer,
    known_dimensions: Size<Option<f32>>,
    flex_lines: &mut [FlexLine],
    constants: &mut AlgoConstants,
) -> f32 {
    // 8. Calculate the cross size of each flex line.
    debug_log!("calculate_cross_size");
    calculate_cross_size(flex_lines, known_dimensions, constants);

    // 9. Handle 'align-content: stretch'.
    debug_log!("handle_align_content_stretch");
    handle_align_content_stretch(flex_lines, known_dimensions, constants);

    // 10. Collapse visibility:collapse items. If any flex items have visibility: collapse,
    //     note the cross size of the line they’re in as the item’s strut size, and restart
    //     layout from the beginning.
    //
    //     In this second layout round, when collecting items into lines, treat the collapsed
    //     items as having zero main size. For the rest of the algorithm following that step,
    //     ignore the collapsed items entirely (as if they were display:none) except that after
    //     calculating the cross size of the lines, if any line’s cross size is less than the
    //     largest strut size among all the collapsed items in the line, set its cross size to
    //     that strut size.
    //
    //     Skip this step in the second layout round.

    // TODO implement once (if ever) we support visibility:collapse

    // 11. Determine the used cross size of each flex item.
    debug_log!("determine_used_cross_size");
    determine_used_cross_size(tree, flex_lines, constants);

    // 9.5. Main-Axis Alignment

    // 12. Distribute any remaining free space.
    debug_log!("distribute_remaining_free_space");
    distribute_remaining_free_space(flex_lines, constants);

    // 9.6. Cross-Axis Alignment

    // 13. Resolve cross-axis auto margins (also includes 14).
    debug_log!("resolve_cross_axis_auto_margins");
    resolve_cross_axis_auto_margins(flex_lines, constants);

    // 15. Determine the flex container’s used cross size.
    debug_log!("determine_container_cross_size");
    determine_container_cross_size(flex_lines, known_dimensions, constants)
}

/// Lays out the children that generate no box (`display: none`) as hidden.
#[inline(never)]
fn perform_hidden_layout_on_hidden_children(tree: &mut impl LayoutFlexboxContainer, node: NodeId) {
    let len = tree.child_count(node);
    for order in 0..len {
        let child = tree.get_child_id(node, order);
        if tree.get_flexbox_child_style(child).box_generation_mode() == BoxGenerationMode::None {
            tree.set_unrounded_layout(child, &Layout::with_order(order as u32));
            tree.perform_child_layout(
                child,
                Size::NONE,
                Size::NONE,
                Size::MAX_CONTENT,
                SizingMode::ContentSize,
                Line::FALSE,
            );
        }
    }
}

/// The container's layout output: its size, the overflow of its content, and its first
/// baseline.
#[inline(never)]
fn container_layout_output(
    flex_lines: &[FlexLine],
    constants: &AlgoConstants,
    overflow_rect: Rect<f32>,
) -> LayoutOutput {
    // 8.5. Flex Container Baselines: calculate the flex container's first baseline
    // See https://www.w3.org/TR/css-flexbox-1/#flex-baselines
    // The baselines are generated from the startmost flex line, where "startmost" refers to the
    // line's visual position: for wrap-reverse containers the cross axis is flipped, so the
    // startmost line is the last line in flex-line order rather than the first.
    let first_line = if constants.is_wrap_reverse { flex_lines.last() } else { flex_lines.first() };
    let first_vertical_baseline = first_line.and_then(|line| {
        if constants.is_column {
            // For column containers the baseline is generated from the startmost item in the line,
            // which for reverse-direction containers is the last item in flex order.
            let item = if constants.dir.is_reverse() { line.items.last() } else { line.items.first() };
            item.map(|child| child.baseline)
        } else {
            line.items
                .iter()
                .find(|item| item.participates_in_baseline_alignment(constants.dir))
                .or_else(|| line.items.iter().next())
                .map(|child| child.baseline)
        }
    });

    LayoutOutput::from_sizes_and_baselines(
        constants.container_size,
        overflow_rect,
        Baselines::from_first(first_vertical_baseline),
    )
}

/// Computes the total space taken up by gaps in an axis given:
///   - The size of each gap
///   - The number of items (children or flex-lines) between which there are gaps
#[inline(always)]
fn sum_axis_gaps(gap: f32, num_items: usize) -> f32 {
    // Gaps only exist between items, so...
    if num_items <= 1 {
        // ...if there are less than 2 items then there are no gaps
        0.0
    } else {
        // ...otherwise there are (num_items - 1) gaps
        gap * (num_items - 1) as f32
    }
}
