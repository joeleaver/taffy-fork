//! Low-level access to the layout algorithms themselves. For a higher-level API, see the [`TaffyTree`](crate::TaffyTree) struct.
//!
//! ### Layout functions
//!
//! The layout functions all take an [`&mut impl LayoutPartialTree`](crate::LayoutPartialTree) parameter, which represents a single container node and it's direct children.
//!
//! | Function                          | Purpose                                                                                                                                                                                            |
//! | ---                               | ---                                                                                                                                                                                                |
//! | [`compute_flexbox_layout`]        | Layout a Flexbox container and it's direct children                                                                                                                                                |
//! | [`compute_grid_layout`]           | Layout a CSS Grid container and it's direct children                                                                                                                                               |
//! | [`compute_block_layout`]          | Layout a Block container and it's direct children                                                                                                                                                  |
//! | [`compute_leaf_layout`]           | Applies common properties like padding/border/aspect-ratio to a node before deferring to a passed closure to determine it's size. Can be applied to nodes like text or image nodes.                |
//! | [`compute_root_layout`]           | Layout the root node of a tree (regardless of it's layout mode). This function is typically called once to begin a layout run.                                                                     |                                                                      |
//! | [`compute_hidden_layout`]         | Mark a node as hidden during layout (like `Display::None`)                                                                                                                                         |
//! | [`compute_cached_layout`]         | Attempts to find a cached layout for the specified node and layout inputs. Uses the provided closure to compute the layout (and then stores the result in the cache) if no cached layout is found. |
//!
//! ### Other functions
//!
//! | Function                          | Requires                                                                                                                                                                                           | Purpose                                                              |
//! | ---                               | ---                                                                                                                                                                                                | ---                                                                  |
//! | [`round_layout`]                  | [`RoundTree`]                                                                                                                                                                                      | Round a tree of float-valued layouts to integer pixels               |
//! | [`print_tree`](crate::print_tree) | [`PrintTree`](crate::PrintTree)                                                                                                                                                                    | Print a debug representation of a node tree and it's computed layout |
//!
//! ### RINCH: stack per level, and which helpers are inlined
//!
//! Layout recurses once per level of the tree, so a function on the recursion path pays its
//! frame once per level (rinch #3177). Those functions are thin spines: a level's work is in
//! helpers that return before, or run after, the call into the level below.
//!
//! - Block's in-flow and float hand-off helpers and flex's base size, hypothetical cross size,
//!   intrinsic contribution, absolute-child and final-layout (`final_item_layout_input`,
//!   `place_flex_item`; rinch #3595) helpers run **once per item** (per child of the
//!   container) and are `#[inline]` (rinch #3566). A debug build never inlines them, so their
//!   locals get no slot in the spine's debug frame, which is where the stack goes; a release
//!   build inlines them, which saves a call per item and, measured, does not grow the spine's
//!   release frame. Inlining flex's final-layout helpers ran 0.36-0.43% fewer instructions on
//!   rinch's four `list_500` relayout benchmarks, with no level's frame larger.
//! - The other per-item helpers were measured (rinch #3595) and stay `#[inline(never)]`, as no
//!   instruction gain could be shown for them. Grid's `measure_item_size_both`,
//!   `measure_item_size` and `lay_out_item`, and block's floated-child `float_item_input` and
//!   `place_float_item`, make a release level of nested grids 55 bytes and of nested floats 48
//!   bytes smaller when inlined, but the instruction change on rinch's grid and table
//!   benchmarks moved with unrelated rinch code: with these and `place_grid_item` inlined, the
//!   430-card grid ran 0.34% fewer on one base and 0.21% more on the next, and the float
//!   helpers alone, which it never calls, moved it 0.51%. Grid's `place_grid_item` alone (a grid level 6% larger),
//!   `resolve_grid_item` (13.6% larger), block's `float_avoiding_placement` (a block level 8%
//!   larger) and the absolutely positioned child's `resolve_absolute_child`,
//!   `fill_size_from_insets`, `measured_absolute_child_size` and `place_absolute_child` (an
//!   absolutely positioned level 5% larger) grow a level's release frame as well. A helper
//!   becomes `#[inline]` only once its release frame and instruction counts are measured.
//! - A helper is `#[inline(never)]` when a release build would otherwise fold large locals into
//!   a spine's frame: [`compute_block_layout`]'s content-based width and hidden children (1,088
//!   bytes a level in `compute_inner` when inlined, 560 without), its in-flow children's final
//!   layout (inlined, it puts its frame on the path of absolutely positioned and floated children
//!   too; rinch #3595), the absolutely positioned children's layout of block and flexbox (one
//!   caller each, the spine: inlined, flexbox's put 920 bytes on every flex level, 1,775 to 1,919
//!   bytes a level instead of 1,087, with no absolutely positioned child anywhere; rinch #3623),
//!   and the other helpers that run once per container and lay children out (flexbox's base
//!   size, container main size, hypothetical cross size and baselines, block's content-based
//!   width; rinch #3623). Whether the optimizer inlines
//!   a helper with no attribute can change with an unrelated move between modules, so a helper
//!   whose inlining matters to the stack says so.
//!
//! rinch measures the bytes per level of both builds (its `docs/internals/paint-and-damage.md`,
//! "Stack depth of layout and paint"); a change to these attributes is measured there.
//!
pub(crate) mod common;
pub(crate) mod leaf;

#[cfg(feature = "block_layout")]
pub(crate) mod block;

#[cfg(feature = "float_layout")]
pub(crate) mod float;

#[cfg(feature = "flexbox")]
pub(crate) mod flexbox;

#[cfg(feature = "grid")]
pub(crate) mod grid;

pub use leaf::compute_leaf_layout;

#[cfg(all(feature = "block_layout", feature = "float_layout"))]
pub use self::block::PendingFloat;
#[cfg(feature = "block_layout")]
pub use self::block::{compute_block_layout, BlockContext, BlockFormattingContext};

#[cfg(feature = "flexbox")]
pub use self::flexbox::compute_flexbox_layout;

#[cfg(feature = "grid")]
pub use self::grid::compute_grid_layout;

#[cfg(feature = "float_layout")]
pub use self::float::{BfcSlot, ContentSlot, FloatContext, FloatIntrinsicWidthCalculator};

#[cfg(feature = "block_layout")]
use self::common::sizing_keyword::resolve_min_max_keyword;
use crate::geometry::{Line, Point, Size};
use crate::style::{AvailableSpace, CoreStyle, Dimension, Overflow};
use crate::tree::{
    Layout, LayoutInput, LayoutOutput, LayoutPartialTree, LayoutPartialTreeExt, NodeId, RoundTree, RunMode, SizingMode,
};
use crate::util::debug::{debug_log, debug_log_node, debug_pop_node, debug_push_node};
use crate::util::sys::round;
use crate::util::ResolveOrZero;
use crate::{CacheTree, MaybeMath, MaybeResolve};

/// RINCH (rinch #1275): a block root's known size (`known`) clamped by its `min-*`/`max-*` sizing
/// keywords (`styles`, with its margins' sums), resolved in the space it is laid out in: its
/// width first, then, at that width, its height where it has one (a content keyword on a height
/// left to its content is that height anyway; a `stretch` floor under it is the root's own,
/// [`common::sizing_keyword::with_own_stretch`]).
#[cfg(feature = "block_layout")]
#[inline(never)]
fn clamp_root_by_min_max_keywords(
    tree: &mut impl LayoutPartialTree,
    root: NodeId,
    (min_style, max_style, margin): (Size<crate::Dimension>, Size<crate::Dimension>, Size<f32>),
    available_space: Size<AvailableSpace>,
    known: Size<Option<f32>>,
) -> Size<Option<f32>> {
    use crate::geometry::AbsoluteAxis;
    let parent_size = available_space.into_options();
    let stretch = parent_size.maybe_sub(margin);
    let mut known = known;
    for axis in [AbsoluteAxis::Horizontal, AbsoluteAxis::Vertical] {
        if axis == AbsoluteAxis::Vertical && known.height.is_none() {
            break;
        }
        let at = Size { width: known.width, height: None };
        let mut resolve = |style: crate::Dimension| {
            if !style.is_sizing_keyword() {
                return None;
            }
            resolve_min_max_keyword(tree, root, style, axis, at, parent_size, available_space, stretch.get_abs(axis))
        };
        let (min, max) = (resolve(min_style.get_abs(axis)), resolve(max_style.get_abs(axis)));
        let size = known.get_abs(axis);
        known.set_abs(axis, size.map(|size| size.maybe_min(max).maybe_max(min)));
    }
    known
}

/// Compute layout for the root node in the tree
pub fn compute_root_layout(tree: &mut impl LayoutPartialTree, root: NodeId, available_space: Size<AvailableSpace>) {
    let mut known_dimensions = Size::NONE;

    #[cfg(feature = "block_layout")]
    {
        use crate::BoxSizing;

        use self::common::sizing_keyword::has_min_max_keyword;

        let parent_size = available_space.into_options();
        let style = tree.get_core_container_style(root);

        if style.is_block() {
            // Pull these out earlier to avoid borrowing issues
            let aspect_ratio = style.aspect_ratio();
            let margin = style.margin().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
            let padding = style.padding().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
            let border = style.border().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
            let padding_border_size = (padding + border).sum_axes();
            let box_sizing_adjustment =
                if style.box_sizing() == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };

            let min_size = style
                .min_size()
                .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
                .maybe_transfer_aspect_ratio(
                    style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis)),
                    aspect_ratio,
                )
                .maybe_add(box_sizing_adjustment);
            let max_size = style
                .max_size()
                .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
                .maybe_transfer_aspect_ratio(
                    style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis)),
                    aspect_ratio,
                )
                .maybe_add(box_sizing_adjustment);
            let clamped_style_size = style
                .size()
                .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
                .maybe_apply_aspect_ratio_except_floor(aspect_ratio, style.ratio_height_is_content_floor())
                .maybe_add(box_sizing_adjustment)
                .maybe_clamp(min_size, max_size);

            // If both min and max in a given axis are set and max <= min then this determines the size in that axis
            let min_max_definite_size = min_size.zip_map(max_size, |min, max| match (min, max) {
                (Some(min), Some(max)) if max <= min => Some(min),
                _ => None,
            });

            // Block nodes automatically stretch fit their width to fit available space if available space is definite
            let available_space_based_size = Size {
                width: available_space.width.into_option().maybe_sub(margin.horizontal_axis_sum()),
                height: None,
            };

            let styled_based_known_dimensions = known_dimensions
                .or(min_max_definite_size)
                .or(clamped_style_size)
                .or(available_space_based_size)
                .maybe_max(padding_border_size);

            // RINCH (rinch #1275): the root's `min-*`/`max-*` sizing keywords, which nothing above
            // it resolves
            let keywords = has_min_max_keyword(style.min_size(), style.max_size())
                .then(|| (style.min_size(), style.max_size(), margin.sum_axes()));
            drop(style);
            known_dimensions = match keywords {
                Some(keywords) => {
                    clamp_root_by_min_max_keywords(tree, root, keywords, available_space, styled_based_known_dimensions)
                        .maybe_max(padding_border_size)
                }
                None => styled_based_known_dimensions,
            };
        }
    }

    // Recursively compute node layout
    let output = tree.perform_child_layout(
        root,
        known_dimensions,
        available_space.into_options(),
        available_space,
        SizingMode::InherentSize,
        Line::FALSE,
    );
    let style = tree.get_core_container_style(root);
    let padding =
        style.padding().resolve_or_zero(available_space.width.into_option(), |val, basis| tree.calc(val, basis));
    let border =
        style.border().resolve_or_zero(available_space.width.into_option(), |val, basis| tree.calc(val, basis));
    let margin =
        style.margin().resolve_or_zero(available_space.width.into_option(), |val, basis| tree.calc(val, basis));
    let scrollbar_size = Size {
        width: if style.overflow().y == Overflow::Scroll { style.scrollbar_width() } else { 0.0 },
        height: if style.overflow().x == Overflow::Scroll { style.scrollbar_width() } else { 0.0 },
    };
    let location = Point {
        x: if style.direction().is_rtl() {
            available_space.width.into_option().map_or(0.0, |available_width| available_width - output.size.width)
        } else {
            0.0
        },
        y: 0.0,
    };
    drop(style);

    tree.set_unrounded_layout(
        root,
        &Layout {
            order: 0,
            location,
            size: output.size,
            #[cfg(feature = "content_size")]
            scrollable_overflow_rect: output.scrollable_overflow_rect,
            scrollbar_size,
            padding,
            border,
            // TODO: support auto margins for root node?
            margin,
        },
    );
}

/// RINCH (rinch #3857): whether a node of this `style`, asked its size with `input`, resolves a size
/// of its own from its parent's height: it has a percentage or `stretch` min or max height, or
/// `height` where it applies its own sizes. [`crate::Cache::store`] is told, as such a node's measure
/// holds under a parent of the same height only.
pub fn reads_parent_height(style: &impl CoreStyle, input: &LayoutInput) -> bool {
    if input.run_mode != RunMode::ComputeSize || input.parent_applies_height_styles {
        return false;
    }
    let of_parent = |size: Dimension| size.into_raw().uses_percentage() || size.is_stretch();
    of_parent(style.min_size().height)
        || of_parent(style.max_size().height)
        || (input.sizing_mode == SizingMode::InherentSize
            && input.known_dimensions.height.is_none()
            && of_parent(style.size().height))
}

/// Attempts to find a cached layout for the specified node and layout inputs.
///
/// Uses the provided closure to compute the layout (and then stores the result in the cache) if no cached layout is found.
#[inline(always)]
pub fn compute_cached_layout<Tree: CacheTree + ?Sized, ComputeFunction>(
    tree: &mut Tree,
    node: NodeId,
    inputs: LayoutInput,
    compute_uncached: ComputeFunction,
) -> LayoutOutput
where
    ComputeFunction: FnOnce(&mut Tree, NodeId, LayoutInput) -> LayoutOutput,
{
    debug_push_node!(node);

    // First we check if we have a cached result for the given input
    let cache_entry = tree.cache_get(node, &inputs);
    if let Some(cached_size_and_baselines) = cache_entry {
        debug_log_node!(inputs);
        debug_log!("RESULT (CACHED)", dbg:cached_size_and_baselines.size);
        debug_pop_node!();
        return cached_size_and_baselines;
    }

    debug_log_node!(inputs);

    let computed_size_and_baselines = compute_uncached(tree, node, inputs);

    // Cache result
    tree.cache_store(node, &inputs, computed_size_and_baselines);

    debug_log!("RESULT", dbg:computed_size_and_baselines.size);
    debug_pop_node!();

    computed_size_and_baselines
}

/// Rounds the calculated layout to exact pixel values
///
/// In order to ensure that no gaps in the layout are introduced we:
///   - Always round based on the cumulative x/y coordinates (relative to the viewport) rather than
///     parent-relative coordinates, the location included (`round(abs) - round(parent abs)`), so a
///     box's rounded absolute position is `round` of its exact one at any depth
///   - Compute width/height by first rounding the top/bottom/left/right and then computing the difference
///     rather than rounding the width/height directly
///
/// See <https://github.com/facebook/yoga/commit/aa5b296ac78f7a22e1aeaf4891243c6bb76488e2> for more context
///
/// In order to prevent innacuracies caused by rounding already-rounded values, we read from `unrounded_layout`
/// and write to `final_layout` (through [`RoundTree`]).
///
/// RINCH: each node's rounded layout is [`rounded_layout`] of its unrounded one and its parent's rounding
/// origin, which is all [`TaffyTree`](crate::TaffyTree) keeps of it (see [`TaffyTree::layout`](crate::TaffyTree::layout)).
pub fn round_layout(tree: &mut impl RoundTree, node_id: NodeId) {
    return round_layout_inner(tree, node_id, Point::ZERO);

    /// Recursive function to apply rounding to all descendents
    fn round_layout_inner(tree: &mut impl RoundTree, node_id: NodeId, parent_origin: Point<f32>) {
        let unrounded_layout = tree.get_unrounded_layout(node_id);
        tree.set_final_layout(node_id, &rounded_layout(&unrounded_layout, parent_origin));

        let origin = rounding_origin(parent_origin, &unrounded_layout);
        let child_count = tree.child_count(node_id);
        for index in 0..child_count {
            let child = tree.get_child_id(node_id, index);
            round_layout_inner(tree, child, origin);
        }
    }
}

/// RINCH: a node's rounding origin: its unrounded position summed from the root rounding started at, given
/// its parent's (`parent_origin`, [`Point::ZERO`] for that root). Rounding is done on these cumulative
/// coordinates rather than parent-relative ones, so that no gaps open between boxes.
#[inline(always)]
pub fn rounding_origin(parent_origin: Point<f32>, unrounded_layout: &Layout) -> Point<f32> {
    Point { x: parent_origin.x + unrounded_layout.location.x, y: parent_origin.y + unrounded_layout.location.y }
}

/// RINCH: the rounded layout of a node whose unrounded layout is `unrounded_layout` and whose parent's
/// [`rounding_origin`] is `parent_origin`: what [`round_layout`] stores for it. A pure function of the two, so a
/// tree may keep the parent's origin (two floats) in place of the rounded layout and compute the latter when it
/// is read.
///
/// Every edge is rounded at its absolute position and the width of each part taken as the difference; the
/// scrollbar size is rounded on its own, and the margin is left unrounded.
pub fn rounded_layout(unrounded_layout: &Layout, parent_origin: Point<f32>) -> Layout {
    let (parent_x, parent_y) = (parent_origin.x, parent_origin.y);
    let origin = rounding_origin(parent_origin, unrounded_layout);
    let (cumulative_x, cumulative_y) = (origin.x, origin.y);
    let mut layout = *unrounded_layout;

    // The location rounds as an absolute edge too: the rounded absolute
    // position minus the parent's. Rounding the parent-relative offset on
    // its own lets the error grow by up to half a pixel per level (ten
    // levels of 13.774px insets land at 140, not round(137.74) = 138,
    // and the box's right edge two pixels past its parent's; rinch #2437).
    layout.location.x = round(cumulative_x) - round(parent_x);
    layout.location.y = round(cumulative_y) - round(parent_y);
    layout.size.width = round(cumulative_x + unrounded_layout.size.width) - round(cumulative_x);
    layout.size.height = round(cumulative_y + unrounded_layout.size.height) - round(cumulative_y);
    layout.scrollbar_size.width = round(unrounded_layout.scrollbar_size.width);
    layout.scrollbar_size.height = round(unrounded_layout.scrollbar_size.height);
    layout.border.left = round(cumulative_x + unrounded_layout.border.left) - round(cumulative_x);
    layout.border.right = round(cumulative_x + unrounded_layout.size.width)
        - round(cumulative_x + unrounded_layout.size.width - unrounded_layout.border.right);
    layout.border.top = round(cumulative_y + unrounded_layout.border.top) - round(cumulative_y);
    layout.border.bottom = round(cumulative_y + unrounded_layout.size.height)
        - round(cumulative_y + unrounded_layout.size.height - unrounded_layout.border.bottom);
    layout.padding.left = round(cumulative_x + unrounded_layout.padding.left) - round(cumulative_x);
    layout.padding.right = round(cumulative_x + unrounded_layout.size.width)
        - round(cumulative_x + unrounded_layout.size.width - unrounded_layout.padding.right);
    layout.padding.top = round(cumulative_y + unrounded_layout.padding.top) - round(cumulative_y);
    layout.padding.bottom = round(cumulative_y + unrounded_layout.size.height)
        - round(cumulative_y + unrounded_layout.size.height - unrounded_layout.padding.bottom);

    #[cfg(feature = "content_size")]
    round_scrollable_overflow_rect(&mut layout, unrounded_layout.scrollable_overflow_rect, cumulative_x, cumulative_y);

    return layout;

    #[cfg(feature = "content_size")]
    #[inline(always)]
    /// Round the scrollable overflow rect.
    /// This is split into a separate function to make it easier to feature flag.
    fn round_scrollable_overflow_rect(
        layout: &mut Layout,
        unrounded_rect: crate::geometry::Rect<f32>,
        cumulative_x: f32,
        cumulative_y: f32,
    ) {
        layout.scrollable_overflow_rect.left = round(cumulative_x + unrounded_rect.left) - round(cumulative_x);
        layout.scrollable_overflow_rect.right = round(cumulative_x + unrounded_rect.right) - round(cumulative_x);
        layout.scrollable_overflow_rect.top = round(cumulative_y + unrounded_rect.top) - round(cumulative_y);
        layout.scrollable_overflow_rect.bottom = round(cumulative_y + unrounded_rect.bottom) - round(cumulative_y);
    }
}

/// Creates a layout for this node and its children, recursively.
/// Each hidden node has zero size and is placed at the origin
pub fn compute_hidden_layout(tree: &mut (impl LayoutPartialTree + CacheTree), node: NodeId) -> LayoutOutput {
    // Clear cache and set zeroed-out layout for the node
    tree.cache_clear(node);
    tree.set_unrounded_layout(node, &Layout::with_order(0));

    // Perform hidden layout on all children
    for index in 0..tree.child_count(node) {
        let child_id = tree.get_child_id(node, index);
        tree.compute_child_layout(child_id, LayoutInput::HIDDEN);
    }

    LayoutOutput::HIDDEN
}

/// A module for unified re-exports of detailed layout info structs, used by low level API
#[cfg(feature = "detailed_layout_info")]
pub mod detailed_info {
    #[cfg(feature = "grid")]
    pub use super::grid::{
        DetailedGridInfo, DetailedGridItemsInfo, DetailedGridTracksInfo, GridLineNames, GridLineNamesIter,
    };
}

#[cfg(test)]
mod tests {
    use super::compute_hidden_layout;
    use crate::geometry::{Point, Size};
    use crate::style::{Display, Style};
    use crate::TaffyTree;

    #[test]
    fn hidden_layout_should_hide_recursively() {
        let mut taffy: TaffyTree<()> = TaffyTree::new();

        let style: Style = Style { display: Display::Flex, size: Size::from_lengths(50.0, 50.0), ..Default::default() };

        let grandchild_00 = taffy.new_leaf(style.clone()).unwrap();
        let grandchild_01 = taffy.new_leaf(style.clone()).unwrap();
        let child_00 = taffy.new_with_children(style.clone(), &[grandchild_00, grandchild_01]).unwrap();

        let grandchild_02 = taffy.new_leaf(style.clone()).unwrap();
        let child_01 = taffy.new_with_children(style.clone(), &[grandchild_02]).unwrap();

        let root = taffy
            .new_with_children(
                Style { display: Display::None, size: Size::from_lengths(50.0, 50.0), ..Default::default() },
                &[child_00, child_01],
            )
            .unwrap();

        compute_hidden_layout(&mut taffy.as_layout_tree(), root);

        // Whatever size and display-mode the nodes had previously,
        // all layouts should resolve to ZERO due to the root's DISPLAY::NONE

        for node in [root, child_00, child_01, grandchild_00, grandchild_01, grandchild_02] {
            let layout = taffy.layout(node).unwrap();
            assert_eq!(layout.size, Size::zero());
            assert_eq!(layout.location, Point::zero());
        }
    }
}
