//! RINCH (rinch #1275): the sizing keywords (`min-content`, `max-content`, `fit-content`,
//! `stretch`) on a block-level child's `min-width`/`max-width`/`min-height`/`max-height`,
//! resolved by its block container, which sizes it (css-sizing-3 §3.1, css-sizing-4 §4).
use super::BlockItem;
use crate::compute::common::sizing_keyword::resolve_min_max_keyword;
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
    let (mut min_size, mut max_size) = sizes;
    if !item.min_max_keywords {
        return (min_size, max_size);
    }
    let style = tree.get_block_child_style(item.node_id);
    let (min_style, max_style) = (style.min_size().get_abs(axis), style.max_size().get_abs(axis));
    drop(style);
    let mut resolve = |style: crate::Dimension| {
        if !measure_content && !style.is_stretch() {
            return None;
        }
        resolve_min_max_keyword(
            tree,
            item.node_id,
            style,
            axis,
            Size { width: known_width, height: None },
            parent_size,
            available_space,
            stretch,
        )
    };
    if min_style.is_sizing_keyword() {
        min_size.set_abs(axis, resolve(min_style));
    }
    if max_style.is_sizing_keyword() {
        max_size.set_abs(axis, resolve(max_style));
    }
    (min_size, max_size)
}
