//! RINCH: how a [`TaffyTree`](crate::TaffyTree) node holds its [`Style`]
//!
//! A `Style` is 592 bytes (with the `grid` feature, about 340 of them the grid's templates,
//! names, areas and placements). Held inline, every slot of the tree's node slotmap paid for
//! one, and the slotmap grows by doubling, so up to as many again of capacity no node uses.
//!
//! So a node holds its style out of line, and two ways cut what that costs:
//!
//! - A node whose style is [`Style::DEFAULT`] holds none at all: [`StoredStyle::get`] lends it
//!   the tree's one default (a `static` cannot hold it: a `Style` is not `Sync`, as a length can
//!   point at a calc value). In rinch that is every text node: half the nodes of a page of
//!   paragraphs.
//! - Nodes with equal styles share one allocation. A UI repeats a few styles over many nodes
//!   (every row of a list or tree has the same row, label and icon styles), so the tree keeps a
//!   [`StyleTable`] of the styles its nodes hold, each once behind an `Rc`, and a node given a
//!   style equal to one already there takes another reference to it. A tree of 1,000 identical
//!   rows holds a handful of styles, not thousands.
//!
//! The table holds a reference to every style a node holds and nothing else: a style leaves
//! the table when its last node lets go of it (the node is removed, restyled or the tree
//! cleared). So it never outgrows the styles in use, and a style held by one node only is
//! rewritten in place and goes back into the table without allocating (with `std`; the table's
//! map grows to its working size once), which keeps restyling a node (an animation writes one
//! every frame) free of allocation as it was when each node owned a box
//! (`tests/style_sharing_allocations.rs`).
//!
//! Where there is no allocator the style stays inline and nothing is shared.

use crate::style::Style;

#[cfg(any(feature = "std", feature = "alloc"))]
pub(crate) use shared::{StoredStyle, StyleTable};

#[cfg(not(any(feature = "std", feature = "alloc")))]
pub(crate) use inline::{StoredStyle, StyleTable};

/// With an allocator: styles out of line, shared between nodes of equal style
#[cfg(any(feature = "std", feature = "alloc"))]
mod shared {
    use super::Style;
    use core::hash::{Hash, Hasher};

    #[cfg(all(feature = "alloc", not(feature = "std")))]
    use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};
    #[cfg(feature = "std")]
    use std::{collections::HashMap, hash::BuildHasherDefault, rc::Rc, vec::Vec};

    /// The table's map from [`style_hash`] to the styles of that hash. With `std` a hash map,
    /// whose removals and insertions never allocate once it has room (it rehashes in place);
    /// with `alloc` only a B-tree, which may split or merge a node as keys come and go.
    #[cfg(feature = "std")]
    type Buckets = HashMap<u64, Bucket, BuildHasherDefault<FxHasher>>;
    /// The table's map without `std`: a B-tree (see the `std` alias above)
    #[cfg(all(feature = "alloc", not(feature = "std")))]
    type Buckets = BTreeMap<u64, Bucket>;

    /// A node's style: shared with every other node of its tree whose style is equal, or absent
    /// when it is [`Style::DEFAULT`]
    #[derive(Debug, PartialEq)]
    pub(crate) struct StoredStyle(Option<Rc<Style>>);

    /// A clone holds a copy of the style of its own, outside any table: a reference shared with
    /// the original would keep the style alive past its table's count of who holds it. The tree
    /// a clone belongs to then shares it through its table ([`StyleTable::adopt`]).
    impl Clone for StoredStyle {
        fn clone(&self) -> Self {
            Self(self.0.as_ref().map(|style| Rc::new(Style::clone(style))))
        }
    }

    impl StoredStyle {
        /// Hold `style`, shared with an equal one already in `table`; nothing for the default
        #[inline]
        pub(crate) fn new(style: Style, table: &mut StyleTable) -> Self {
            Self(table.intern(None, style))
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

        /// Replace the style. An equal style changes nothing; a style no other node holds is
        /// rewritten in place, so restyling a node does not allocate.
        #[inline]
        pub(crate) fn set(&mut self, style: Style, table: &mut StyleTable) {
            if let Some(current) = &self.0 {
                if **current == style {
                    return;
                }
            } else if style == Style::DEFAULT {
                return;
            }
            self.0 = table.intern(self.0.take(), style);
        }

        /// Let go of the style, as the node is removed from `table`'s tree
        #[inline]
        pub(crate) fn release(self, table: &mut StyleTable) {
            if let Some(style) = self.0 {
                table.release(style);
            }
        }

        /// Whether the node holds a style of its own (not the shared default)
        #[cfg(test)]
        pub(crate) fn is_boxed(&self) -> bool {
            self.0.is_some()
        }

        /// Whether two nodes hold the very same allocation
        #[cfg(test)]
        pub(crate) fn shares_with(&self, other: &Self) -> bool {
            match (&self.0, &other.0) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                _ => false,
            }
        }
    }

    /// The styles of one hash. Nearly always one, held inline; several when styles differ only
    /// in fields [`style_hash`] leaves out, or when a style is not equal to itself (a NaN
    /// `f32`), which is never matched and so may be held several times.
    #[derive(Debug)]
    enum Bucket {
        /// The one style of this hash
        One(Rc<Style>),
        /// Several (never fewer than one: an emptied bucket leaves the map). It does not go
        /// back to [`Bucket::One`] as styles leave, so a style rewritten in place goes back
        /// into the room it left without allocating.
        Many(Vec<Rc<Style>>),
    }

    impl Bucket {
        /// A style of this bucket equal to `style`
        fn find(&self, style: &Style) -> Option<&Rc<Style>> {
            match self {
                Bucket::One(held) => (**held == *style).then_some(held),
                Bucket::Many(held) => held.iter().find(|held| ***held == *style),
            }
        }

        /// Add `style`
        fn push(&mut self, style: Rc<Style>) {
            match self {
                Bucket::One(_) => {
                    let Bucket::One(first) = core::mem::replace(self, Bucket::Many(Vec::new())) else {
                        unreachable!("matched as one")
                    };
                    *self = Bucket::Many(Vec::from([first, style]));
                }
                Bucket::Many(held) => held.push(style),
            }
        }

        /// Take out `style` (this very allocation): `None` when it is not here, else whether
        /// the bucket is now empty
        fn remove(&mut self, style: &Rc<Style>) -> Option<bool> {
            match self {
                Bucket::One(held) => Rc::ptr_eq(held, style).then_some(true),
                Bucket::Many(held) => {
                    let at = held.iter().position(|held| Rc::ptr_eq(held, style))?;
                    held.swap_remove(at);
                    Some(held.is_empty())
                }
            }
        }

        /// How many styles it holds
        #[cfg(test)]
        fn len(&self) -> usize {
            match self {
                Bucket::One(_) => 1,
                Bucket::Many(held) => held.len(),
            }
        }
    }

    /// The styles a tree's nodes hold, each once, found by a hash of the style
    ///
    /// A style is found for sharing by `==` and removed by pointer, which needs neither `Eq`
    /// nor a hash of every field.
    #[derive(Debug, Default)]
    pub(crate) struct StyleTable {
        /// Every style a node of the tree holds, by [`style_hash`]
        buckets: Buckets,
    }

    impl StyleTable {
        /// An empty table
        pub(crate) fn new() -> Self {
            Self::default()
        }

        /// The styles held (counting each shared one once)
        #[cfg(test)]
        pub(crate) fn len(&self) -> usize {
            self.buckets.values().map(Bucket::len).sum()
        }

        /// Forget every style, as the tree drops all its nodes
        pub(crate) fn clear(&mut self) {
            self.buckets.clear();
        }

        /// What a node that held `old` (or nothing) holds once its style is `style`: nothing for
        /// the default, else an equal style already in the table, else `old`'s allocation
        /// rewritten when no other node holds it, else a new one.
        fn intern(&mut self, old: Option<Rc<Style>>, style: Style) -> Option<Rc<Style>> {
            if style == Style::DEFAULT {
                if let Some(old) = old {
                    self.release(old);
                }
                return None;
            }
            let hash = style_hash(&style);
            if let Some(equal) = self.buckets.get(&hash).and_then(|bucket| bucket.find(&style)) {
                let equal = Rc::clone(equal);
                if let Some(old) = old {
                    self.release(old);
                }
                return Some(equal);
            }
            let held = match old {
                // Only this node and the table hold it: take it out of the table and rewrite it.
                Some(mut old) if Rc::strong_count(&old) == 2 && self.remove(&old) => {
                    *Rc::get_mut(&mut old).expect("no reference but the node's is left") = style;
                    old
                }
                Some(old) => {
                    self.release(old);
                    Rc::new(style)
                }
                None => Rc::new(style),
            };
            match self.buckets.get_mut(&hash) {
                Some(bucket) => bucket.push(Rc::clone(&held)),
                None => {
                    self.buckets.insert(hash, Bucket::One(Rc::clone(&held)));
                }
            }
            Some(held)
        }

        /// A node lets go of `style`: the table forgets it when no other node holds it
        fn release(&mut self, style: Rc<Style>) {
            if Rc::strong_count(&style) == 2 {
                self.remove(&style);
            }
        }

        /// Take `style` (this very allocation) out of the table; whether it was there
        fn remove(&mut self, style: &Rc<Style>) -> bool {
            let hash = style_hash(style);
            let Some(bucket) = self.buckets.get_mut(&hash) else { return false };
            match bucket.remove(style) {
                None => false,
                Some(emptied) => {
                    if emptied {
                        self.buckets.remove(&hash);
                    }
                    true
                }
            }
        }

        /// Share the style of a node of a copy of the tree, whose table this is. `stored` is the
        /// copy's clone, which holds a style outside any table (see [`StoredStyle`]'s `Clone`).
        pub(crate) fn adopt(&mut self, stored: &mut StoredStyle) {
            if let Some(style) = stored.0.take() {
                let style = Rc::try_unwrap(style).unwrap_or_else(|shared| Style::clone(&shared));
                stored.0 = self.intern(None, style);
            }
        }
    }

    /// A hash of the fields that most often tell two styles apart. Equal styles hash equal (each
    /// field hashed compares by exactly the bits hashed), and styles alike in all of them share
    /// a bucket, where `==` tells them apart. `f32` fields are left out: `0.0 == -0.0` with
    /// different bits.
    fn style_hash(style: &Style) -> u64 {
        let mut h = FxHasher(0);
        core::mem::discriminant(&style.display).hash(&mut h);
        core::mem::discriminant(&style.position).hash(&mut h);
        core::mem::discriminant(&style.box_sizing).hash(&mut h);
        #[cfg(feature = "float_layout")]
        {
            core::mem::discriminant(&style.float).hash(&mut h);
            core::mem::discriminant(&style.clear).hash(&mut h);
        }
        for length in [style.size.width.0, style.size.height.0] {
            h.write_u64(length.raw_bits());
        }
        let sizes = [style.min_size, style.max_size];
        for length in sizes.iter().flat_map(|s| [s.width.0, s.height.0]) {
            h.write_u64(length.raw_bits());
        }
        let auto_rects = [style.inset, style.margin];
        for length in auto_rects.iter().flat_map(|r| [r.left.0, r.right.0, r.top.0, r.bottom.0]) {
            h.write_u64(length.raw_bits());
        }
        let rects = [style.padding, style.border];
        for length in rects.iter().flat_map(|r| [r.left.0, r.right.0, r.top.0, r.bottom.0]) {
            h.write_u64(length.raw_bits());
        }
        h.finish()
    }

    /// The Fx hash (rustc's): a rotate, xor and multiply a word. The table is the tree's own and
    /// its keys come from styles, not from anyone choosing collisions.
    #[derive(Default)]
    struct FxHasher(u64);

    impl Hasher for FxHasher {
        #[inline]
        fn write(&mut self, bytes: &[u8]) {
            for chunk in bytes.chunks(8) {
                let mut word = [0u8; 8];
                word[..chunk.len()].copy_from_slice(chunk);
                self.write_u64(u64::from_le_bytes(word));
            }
        }

        #[inline]
        fn write_u64(&mut self, word: u64) {
            self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }

        #[inline]
        fn finish(&self) -> u64 {
            self.0
        }
    }
}

/// Without an allocator: every node holds its style inline
#[cfg(not(any(feature = "std", feature = "alloc")))]
mod inline {
    use super::Style;

    /// A node's style, inline (there is no allocator to box it with)
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct StoredStyle(Style);

    impl StoredStyle {
        /// Hold `style`
        #[inline]
        pub(crate) fn new(style: Style, _table: &mut StyleTable) -> Self {
            Self(style)
        }

        /// The style (`default` is for the shared form, which lends it to a node without one)
        #[inline(always)]
        pub(crate) fn get<'a>(&'a self, _default: &'a Style) -> &'a Style {
            &self.0
        }

        /// Replace the style
        #[inline]
        pub(crate) fn set(&mut self, style: Style, _table: &mut StyleTable) {
            self.0 = style;
        }

        /// Let go of the style (nothing to do: it is inline)
        #[inline]
        pub(crate) fn release(self, _table: &mut StyleTable) {}
    }

    /// Nothing: no style is shared without an allocator
    #[derive(Debug, Default)]
    pub(crate) struct StyleTable;

    impl StyleTable {
        /// An empty table
        pub(crate) const fn new() -> Self {
            Self
        }

        /// Forget every style (there are none)
        pub(crate) fn clear(&mut self) {}

        /// Nothing to share: the copied style is the copy's own
        pub(crate) fn adopt(&mut self, _stored: &mut StoredStyle) {}
    }
}

#[cfg(all(test, any(feature = "std", feature = "alloc")))]
#[path = "stored_style_tests.rs"]
mod tests;
