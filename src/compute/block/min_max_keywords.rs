//! RINCH (rinch #1275): the sizing keywords (`min-content`, `max-content`, `fit-content`,
//! `stretch`) on a block-level child's `min-width`/`max-width`/`min-height`/`max-height`,
//! resolved by its block container, which sizes it (css-sizing-3 §3.1, css-sizing-4 §4).
use super::BlockItem;
use crate::compute::common::sizing_keyword::resolve_min_max_keywords_in_axis;
use crate::geometry::{AbsoluteAxis, Line, Rect, Size};
use crate::style::{AvailableSpace, CoreStyle};
use crate::tree::LayoutBlockContainer;

/// `sizes`, `item`'s min and max size, with its sizing keywords in `axis` resolved into them.
///
/// - In the inline axis a content keyword is the item measured under that constraint;
///   `fit-content` is measured in `stretch`, and `stretch` is it (the room for its border box).
/// - In the block axis a content keyword is the item's content height at `known_width`;
///   `stretch` is the containing block's height less the item's margins. A content keyword is
///   resolved only where the item's height is not its content's anyway (`measure_content`): an
///   `auto` height lays out to exactly the size such a keyword stands for.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn with_min_max_keywords(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    axis: AbsoluteAxis,
    known_width: Option<f32>,
    parent_size: Size<Option<f32>>,
    available_space: Size<AvailableSpace>,
    stretch: Option<f32>,
    measure_content: bool,
    sizes: (Size<Option<f32>>, Size<Option<f32>>),
) -> (Size<Option<f32>>, Size<Option<f32>>) {
    if !item.min_max_keywords {
        return sizes;
    }
    let style = tree.get_block_child_style(item.node_id);
    let styles = (style.min_size(), style.max_size());
    drop(style);
    resolve_min_max_keywords_in_axis(
        tree,
        item.node_id,
        styles,
        axis,
        known_width,
        parent_size,
        available_space,
        stretch,
        measure_content,
        sizes,
    )
}

/// RINCH (rinch #3824): whether `item`'s `min-height` or `max-height` is `stretch`, which its own
/// layout resolves from [`crate::LayoutInput::block_stretch_ignores_margins`]
pub(super) fn has_block_stretch_min_max(tree: &impl LayoutBlockContainer, item: &BlockItem) -> bool {
    let style = tree.get_block_child_style(item.node_id);
    style.min_size().height.is_stretch() || style.max_size().height.is_stretch()
}

/// RINCH (rinch #3824): the part of an in-flow item's top and bottom margins (`margin`) that the
/// room a block-axis `stretch` fills leaves out: a margin at an edge in `ignored` is not taken
/// out. Chrome 159 gives a `margin: 10px 0; height: stretch` child of a 300px block 300, of one
/// with a top border 290, of one with both borders, a `flow-root` or a scroll container 280;
/// negative margins likewise (320 with both borders).
#[inline]
pub(super) fn stretch_block_margin_sum(margin: Rect<f32>, ignored: Line<bool>) -> f32 {
    let top = if ignored.start { 0.0 } else { margin.top };
    let bottom = if ignored.end { 0.0 } else { margin.bottom };
    top + bottom
}
