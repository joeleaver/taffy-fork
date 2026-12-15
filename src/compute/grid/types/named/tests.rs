use super::*;
use crate::style::GenericGridPlacement;
use crate::sys::DefaultCheapStr;
use crate::GridTemplateAreas;
use crate::Style;

fn resolver(explicit_track_count: u16) -> NamedLineResolver<DefaultCheapStr> {
    let mut resolver = NamedLineResolver::new(&Style::DEFAULT, 0, 0);
    resolver.set_explicit_column_count(explicit_track_count);
    resolver
}

fn resolved_start_line(
    resolver: &NamedLineResolver<DefaultCheapStr>,
    placement: GridPlacement<DefaultCheapStr>,
) -> i16 {
    let resolved = resolver.resolve_column_names(&Line { start: placement, end: GridPlacement::Auto });
    match resolved.start {
        GenericGridPlacement::Line(line) => line.as_i16(),
        _ => panic!("expected a resolved line"),
    }
}

#[test]
fn extreme_missing_named_line_indices_do_not_overflow() {
    let resolver = resolver(10_000);
    assert_eq!(
        resolved_start_line(&resolver, GridPlacement::NamedLine(DefaultCheapStr::from("missing"), i16::MAX)),
        i16::MAX
    );
    assert_eq!(
        resolved_start_line(&resolver, GridPlacement::NamedLine(DefaultCheapStr::from("missing"), i16::MIN)),
        i16::MIN
    );
}

/// `[s] 97px [m] 213px [m] 71px [e]` in the column axis: three tracks, `m` on lines 2 and 3
fn columns_s_m_m_e() -> NamedLineResolver<DefaultCheapStr> {
    let mut resolver = resolver(3);
    for (name, line) in [("s", 1), ("m", 2), ("m", 3), ("e", 4)] {
        upsert_line_name_map(&mut resolver.column_lines, DefaultCheapStr::from(name), line);
    }
    resolver
}

fn resolved_columns(
    resolver: &NamedLineResolver<DefaultCheapStr>,
    start: GridPlacement<DefaultCheapStr>,
    end: GridPlacement<DefaultCheapStr>,
) -> (i16, i16) {
    let resolved = resolver.resolve_column_names(&Line { start, end });
    match (resolved.start, resolved.end) {
        (GenericGridPlacement::Line(start), GenericGridPlacement::Line(end)) => (start.as_i16(), end.as_i16()),
        other => panic!("expected two resolved lines, got {other:?}"),
    }
}

fn named(name: &str, idx: i16) -> GridPlacement<DefaultCheapStr> {
    GridPlacement::NamedLine(DefaultCheapStr::from(name), idx)
}

fn named_span(name: &str, idx: u16) -> GridPlacement<DefaultCheapStr> {
    GridPlacement::NamedSpan(DefaultCheapStr::from(name), idx)
}

fn line(line: i16) -> GridPlacement<DefaultCheapStr> {
    GridPlacement::Line(GridLine::from(line))
}

/// A negative index past the named lines counts on into the implicit lines *before* the
/// explicit grid (css-grid-2 §8.3): with three tracks, `-5` is the line before line 1
/// and `-6` the one before that.
#[test]
fn negative_index_past_the_named_lines_is_before_the_grid() {
    let resolver = columns_s_m_m_e();
    // Two `m` lines: `m -3` is one implicit line before line 1, `m -4` two
    assert_eq!(resolved_start_line(&resolver, named("m", -3)), -5);
    assert_eq!(resolved_start_line(&resolver, named("m", -4)), -6);
    // Within the named lines, unchanged
    assert_eq!(resolved_start_line(&resolver, named("m", -1)), 3);
    assert_eq!(resolved_start_line(&resolver, named("m", -2)), 2);
    // A name no line carries: every implicit line carries it
    assert_eq!(resolved_start_line(&resolver, named("nosuch", -1)), -5);
    assert_eq!(resolved_start_line(&resolver, named("nosuch", -2)), -6);
    assert_eq!(resolved_start_line(&resolver, named("nosuch", 1)), 5);
    // Positive past the named lines: after the grid, unchanged
    assert_eq!(resolved_start_line(&resolver, named("m", 3)), 5);
}

/// `span <name> N / <line>` counts back from the end line, so the nearest line is the first
#[test]
fn span_name_before_a_line_counts_back_from_it() {
    let resolver = columns_s_m_m_e();
    assert_eq!(resolved_columns(&resolver, named_span("m", 1), named("e", 0)), (3, 4));
    assert_eq!(resolved_columns(&resolver, named_span("m", 2), named("e", 0)), (2, 4));
    // Past the named lines: implicit lines before the grid
    assert_eq!(resolved_columns(&resolver, named_span("m", 3), named("e", 0)), (-5, 4));
    // A negative end line: `-1` is line 4, `-2` line 3
    assert_eq!(resolved_columns(&resolver, named_span("m", 1), line(-1)), (3, -1));
    assert_eq!(resolved_columns(&resolver, named_span("m", 1), line(-2)), (2, -2));
    // An end line before the grid: every line before it is implicit and carries the name
    assert_eq!(resolved_columns(&resolver, named_span("m", 1), line(-6)), (-7, -6));
}

/// `<line> / span <name> N` counts on from the start line
#[test]
fn span_name_after_a_line_counts_on_from_it() {
    let resolver = columns_s_m_m_e();
    // A negative start line: `-4` is line 1, `-3` line 2
    assert_eq!(resolved_columns(&resolver, line(-4), named_span("m", 1)), (-4, 2));
    assert_eq!(resolved_columns(&resolver, line(-3), named_span("m", 1)), (-3, 3));
    // Past the named lines: implicit lines after the grid
    assert_eq!(resolved_columns(&resolver, line(2), named_span("m", 3)), (2, 6));
    // A start line already past the grid: the lines after it
    assert_eq!(resolved_columns(&resolver, line(6), named_span("nosuch", 1)), (6, 7));
}

#[test]
fn large_named_span_does_not_wrap_negative() {
    let resolver = resolver(10_000);
    let resolved = resolver.resolve_column_names(&Line {
        start: GridPlacement::Line(GridLine::from(1)),
        end: GridPlacement::NamedSpan(DefaultCheapStr::from("missing"), u16::MAX),
    });
    match resolved.end {
        GenericGridPlacement::Line(line) => assert_eq!(line.as_i16(), i16::MAX),
        _ => panic!("expected a resolved line"),
    }
}

#[test]
fn area_lines_saturate_when_converted_to_grid_lines() {
    let style = Style {
        grid_template_areas: Some(GridTemplateAreas {
            areas: vec![GridTemplateArea {
                name: DefaultCheapStr::from("area"),
                row_start: 1,
                row_end: 2,
                column_start: u16::MAX,
                column_end: u16::MAX,
            }],
            row_count: 1,
            column_count: u16::MAX,
        }),
        ..Style::DEFAULT
    };
    let resolver = NamedLineResolver::new(&style, 0, 0);
    assert_eq!(
        resolved_start_line(&resolver, GridPlacement::NamedLine(DefaultCheapStr::from("area-start"), 1)),
        i16::MAX
    );
}
