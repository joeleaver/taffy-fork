//! RINCH (rinch #1275): the sizing keywords (`min-content`, `max-content`, `fit-content`,
//! `stretch`) on a block-level child's `min-width`/`max-width`/`min-height`/`max-height`,
//! resolved by its block container, which sizes it (css-sizing-3 §3.1, css-sizing-4 §4).
use super::BlockItem;
use crate::compute::common::sizing_keyword::resolve_min_max_keywords_in_axis;
use crate::geometry::{AbsoluteAxis, Size};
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
