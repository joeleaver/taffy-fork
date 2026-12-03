//! RINCH: how a [`TaffyTree`](crate::TaffyTree) node holds its [`Style`]
//!
//! A `Style` is 592 bytes (with the `grid` feature, about 340 of them the grid's templates,
//! names, areas and placements). Held inline, every slot of the tree's node slotmap paid for
//! one, and the slotmap grows by doubling, so up to as many again of capacity no node uses. Many
//! nodes keep the default style all their lives (in rinch, every text node: half the nodes of a
//! page of paragraphs). So a node holds its style boxed, and a node whose style is
//! [`Style::DEFAULT`] holds none at all: [`StoredStyle::get`] lends it the tree's one default
//! (a `static` cannot hold it: a `Style` is not `Sync`, as a length can point at a calc value).
//! Where there is no allocator the style stays inline.

use crate::style::Style;
#[cfg(all(feature = "alloc", not(feature = "std")))]
use alloc::boxed::Box;

/// A node's style: boxed, or absent when it is [`Style::DEFAULT`]
#[cfg(any(feature = "std", feature = "alloc"))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoredStyle(Option<Box<Style>>);

#[cfg(any(feature = "std", feature = "alloc"))]
impl StoredStyle {
    /// Hold `style`, allocating only when it is not the default
    #[inline]
    pub(crate) fn new(style: Style) -> Self {
        if style == Style::DEFAULT {
            Self(None)
        } else {
            Self(Some(Box::new(style)))
        }
    }

    /// The style, `default` (which must be [`Style::DEFAULT`]) when the node has none of its own
    #[inline(always)]
    pub(crate) fn get<'a>(&'a self, default: &'a Style) -> &'a Style {
        debug_assert!(*default == Style::DEFAULT);
        match &self.0 {
            Some(style) => style,
            None => default,
        }
    }

    /// Replace the style: in place when the node already has a box, so restyling a node does
    /// not allocate; the box is freed when the style goes back to the default.
    #[inline]
    pub(crate) fn set(&mut self, style: Style) {
        if style == Style::DEFAULT {
            self.0 = None;
        } else if let Some(boxed) = &mut self.0 {
            **boxed = style;
        } else {
            self.0 = Some(Box::new(style));
        }
    }

    /// Whether the node holds a style of its own (not the shared default)
    #[cfg(test)]
    pub(crate) fn is_boxed(&self) -> bool {
        self.0.is_some()
    }
}

/// A node's style, inline (there is no allocator to box it with)
#[cfg(not(any(feature = "std", feature = "alloc")))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoredStyle(Style);

#[cfg(not(any(feature = "std", feature = "alloc")))]
impl StoredStyle {
    /// Hold `style`
    #[inline]
    pub(crate) fn new(style: Style) -> Self {
        Self(style)
    }

    /// The style (`default` is for the boxed form, which lends it to a node without one)
    #[inline(always)]
    pub(crate) fn get<'a>(&'a self, _default: &'a Style) -> &'a Style {
        &self.0
    }

    /// Replace the style
    #[inline]
    pub(crate) fn set(&mut self, style: Style) {
        self.0 = style;
    }
}

#[cfg(all(test, any(feature = "std", feature = "alloc")))]
mod tests {
    use super::StoredStyle;
    use crate::style::{Display, Style};

    #[test]
    fn a_default_style_is_not_boxed() {
        let default = Style::DEFAULT;
        let stored = StoredStyle::new(Style::DEFAULT);
        assert!(!stored.is_boxed());
        assert!(core::ptr::eq(stored.get(&default), &default));
        assert_eq!(core::mem::size_of::<StoredStyle>(), core::mem::size_of::<usize>());
    }

    #[test]
    fn a_style_of_its_own_is_boxed_and_returns_to_the_default() {
        let default = Style::DEFAULT;
        let block = Style { display: Display::Block, ..Style::DEFAULT };
        let mut stored = StoredStyle::new(block.clone());
        assert!(stored.is_boxed());
        assert_eq!(*stored.get(&default), block);

        let none = Style { display: Display::None, ..Style::DEFAULT };
        stored.set(none.clone());
        assert_eq!(*stored.get(&default), none);

        stored.set(Style::default());
        assert!(!stored.is_boxed());
        assert_eq!(*stored.get(&default), Style::DEFAULT);

        stored.set(block.clone());
        assert!(stored.is_boxed());
        assert_eq!(*stored.get(&default), block);
    }

    #[test]
    fn styles_compare_by_value_however_they_are_held() {
        let block = Style { display: Display::Block, ..Style::DEFAULT };
        let mut stored = StoredStyle::new(block);
        stored.set(Style::DEFAULT);
        assert_eq!(stored, StoredStyle::new(Style::DEFAULT));
    }
}
