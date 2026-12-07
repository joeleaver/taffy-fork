//! RINCH: tests of how a node holds its style (`stored_style.rs`)

use super::{StoredStyle, StyleTable};
use crate::style::{Dimension, Display, Style};
use crate::TaffyTree;

fn block() -> Style {
    Style { display: Display::Block, ..Style::DEFAULT }
}

fn sized(width: f32) -> Style {
    Style { size: crate::geometry::Size { width: Dimension::length(width), height: Dimension::auto() }, ..block() }
}

#[test]
fn a_default_style_is_not_boxed() {
    let mut table = StyleTable::new();
    let default = Style::DEFAULT;
    let stored = StoredStyle::new(Style::DEFAULT, &mut table);
    assert!(!stored.is_boxed());
    assert!(core::ptr::eq(stored.get(&default), &default));
    assert_eq!(table.len(), 0);
    assert_eq!(core::mem::size_of::<StoredStyle>(), core::mem::size_of::<usize>());
}

#[test]
fn a_style_of_its_own_is_boxed_and_returns_to_the_default() {
    let mut table = StyleTable::new();
    let default = Style::DEFAULT;
    let mut stored = StoredStyle::new(block(), &mut table);
    assert!(stored.is_boxed());
    assert_eq!(*stored.get(&default), block());

    let none = Style { display: Display::None, ..Style::DEFAULT };
    stored.set(none.clone(), &mut table);
    assert_eq!(*stored.get(&default), none);
    assert_eq!(table.len(), 1);

    stored.set(Style::default(), &mut table);
    assert!(!stored.is_boxed());
    assert_eq!(*stored.get(&default), Style::DEFAULT);
    assert_eq!(table.len(), 0);

    stored.set(block(), &mut table);
    assert!(stored.is_boxed());
    assert_eq!(*stored.get(&default), block());
    stored.release(&mut table);
    assert_eq!(table.len(), 0);
}

#[test]
fn styles_compare_by_value_however_they_are_held() {
    let mut table = StyleTable::new();
    let mut stored = StoredStyle::new(block(), &mut table);
    stored.set(Style::DEFAULT, &mut table);
    assert_eq!(stored, StoredStyle::new(Style::DEFAULT, &mut table));
}

#[test]
fn equal_styles_share_one_allocation_and_unequal_ones_do_not() {
    let mut table = StyleTable::new();
    let a = StoredStyle::new(sized(10.0), &mut table);
    let b = StoredStyle::new(sized(10.0), &mut table);
    let c = StoredStyle::new(sized(20.0), &mut table);
    assert!(a.shares_with(&b));
    assert!(!a.shares_with(&c));
    assert_eq!(table.len(), 2);

    // The style stays in the table until its last holder lets go.
    a.release(&mut table);
    assert_eq!(table.len(), 2);
    b.release(&mut table);
    assert_eq!(table.len(), 1);
    c.release(&mut table);
    assert_eq!(table.len(), 0);
}

#[test]
fn styles_alike_in_every_hashed_field_are_told_apart_by_value() {
    // `flex_grow` is not hashed: these two land in one bucket.
    let mut table = StyleTable::new();
    let grow = |g: f32| Style { flex_grow: g, ..block() };
    let a = StoredStyle::new(grow(1.0), &mut table);
    let b = StoredStyle::new(grow(2.0), &mut table);
    let c = StoredStyle::new(grow(2.0), &mut table);
    assert!(!a.shares_with(&b));
    assert!(b.shares_with(&c));
    assert_eq!(table.len(), 2);
    let default = Style::DEFAULT;
    assert_eq!(a.get(&default).flex_grow, 1.0);
    assert_eq!(b.get(&default).flex_grow, 2.0);
    for s in [a, b, c] {
        s.release(&mut table);
    }
    assert_eq!(table.len(), 0);
}

#[test]
fn zero_and_negative_zero_share_as_they_compare_equal() {
    let mut table = StyleTable::new();
    let a = StoredStyle::new(Style { flex_grow: 0.5, flex_shrink: 0.0, ..block() }, &mut table);
    let b = StoredStyle::new(Style { flex_grow: 0.5, flex_shrink: -0.0, ..block() }, &mut table);
    assert!(a.shares_with(&b));
}

#[test]
fn a_style_unequal_to_itself_is_still_released() {
    // NaN != NaN, so no node can share it; each holder gets its own, and each leaves the table.
    let mut table = StyleTable::new();
    let nan = || Style { flex_grow: f32::NAN, ..block() };
    let a = StoredStyle::new(nan(), &mut table);
    let mut b = StoredStyle::new(nan(), &mut table);
    assert!(!a.shares_with(&b));
    assert_eq!(table.len(), 2);
    b.set(nan(), &mut table);
    assert_eq!(table.len(), 2);
    a.release(&mut table);
    b.release(&mut table);
    assert_eq!(table.len(), 0);
}

#[test]
fn restyling_a_node_alone_in_its_style_rewrites_it_in_place() {
    let mut table = StyleTable::new();
    let default = Style::DEFAULT;
    let mut stored = StoredStyle::new(sized(10.0), &mut table);
    let before: *const Style = stored.get(&default);
    stored.set(sized(11.0), &mut table);
    assert!(core::ptr::eq(stored.get(&default), before), "a style no one else holds is reused");
    assert_eq!(*stored.get(&default), sized(11.0));
    assert_eq!(table.len(), 1);

    // Once shared, a restyle leaves the other holder's style alone.
    let other = StoredStyle::new(sized(11.0), &mut table);
    assert!(other.shares_with(&stored));
    stored.set(sized(12.0), &mut table);
    assert_eq!(*other.get(&default), sized(11.0));
    assert_eq!(*stored.get(&default), sized(12.0));
    assert_eq!(table.len(), 2);

    // A restyle to a style another node holds takes that one, and the old one leaves the table.
    stored.set(sized(11.0), &mut table);
    assert!(other.shares_with(&stored));
    assert_eq!(table.len(), 1);
}

#[test]
fn a_tree_shares_equal_styles_and_forgets_them_with_their_nodes() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let rows: Vec<_> = (0..100).map(|_| taffy.new_leaf(sized(10.0)).unwrap()).collect();
    let text = taffy.new_leaf(Style::DEFAULT).unwrap();
    let odd = taffy.new_leaf(sized(30.0)).unwrap();
    assert_eq!(taffy.styles_held(), 2);
    assert!(rows.iter().all(|&r| taffy.share_style(r, rows[0])));
    assert!(!taffy.share_style(text, rows[0]));

    taffy.set_style(rows[3], sized(30.0)).unwrap();
    assert!(taffy.share_style(rows[3], odd));
    assert_eq!(*taffy.style(rows[3]).unwrap(), sized(30.0));
    assert_eq!(*taffy.style(rows[4]).unwrap(), sized(10.0));

    taffy.remove(odd).unwrap();
    assert_eq!(taffy.styles_held(), 2);
    taffy.remove(rows[3]).unwrap();
    assert_eq!(taffy.styles_held(), 1);
    for &r in rows.iter().filter(|&&r| r != rows[3]) {
        taffy.remove(r).unwrap();
    }
    assert_eq!(taffy.styles_held(), 0);

    taffy.new_leaf(sized(10.0)).unwrap();
    taffy.clear();
    assert_eq!(taffy.styles_held(), 0);
}

#[test]
fn a_copy_of_a_tree_holds_styles_of_its_own() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let a = taffy.new_leaf(sized(10.0)).unwrap();
    let b = taffy.new_leaf(sized(10.0)).unwrap();
    let mut copy = taffy.clone();
    assert_eq!(copy.styles_held(), 1);
    assert!(copy.share_style(a, b), "the copy shares within itself");

    // Restyling one tree's node, and dropping its other nodes, leaves the other tree alone.
    copy.set_style(a, sized(20.0)).unwrap();
    assert_eq!(*taffy.style(a).unwrap(), sized(10.0));
    taffy.remove(a).unwrap();
    taffy.remove(b).unwrap();
    assert_eq!(taffy.styles_held(), 0);
    assert_eq!(copy.styles_held(), 2);
    assert_eq!(*copy.style(b).unwrap(), sized(10.0));
    assert_eq!(*copy.style(a).unwrap(), sized(20.0));
}

#[test]
fn a_cloned_style_is_a_copy_outside_the_table() {
    let mut table = StyleTable::new();
    let a = StoredStyle::new(sized(10.0), &mut table);
    let copy = a.clone();
    assert_eq!(copy, a);
    assert!(!copy.shares_with(&a), "a clone shares nothing, so the table's count stays true");
    drop(copy);
    a.release(&mut table);
    assert_eq!(table.len(), 0);
}
