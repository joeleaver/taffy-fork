use super::compute_explicit_grid_size_in_axis;
use super::initialize_grid_tracks;
use crate::compute::grid::explicit_grid::AutoRepeatStrategy;
use crate::compute::grid::types::GridTrackKind;
use crate::compute::grid::types::TrackCounts;
use crate::compute::grid::util::*;
use crate::geometry::AbsoluteAxis;
use crate::prelude::*;
use crate::sys::DefaultCheapStr;

#[test]
fn explicit_grid_sizing_no_repeats() {
    let grid_style = (600.0, 600.0, 2, 4).into_grid();
    let preferred_size = grid_style.size.map(|s| s.into_option());
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 2);
    assert_eq!(row_count, 4);
    assert_eq!(auto_col_reps, 0);
    assert_eq!(auto_row_reps, 0);
}

#[test]
fn explicit_grid_sizing_auto_fill_exact_fit() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        size: Size { width: length(120.0), height: length(80.0) },
        grid_template_columns: vec![repeat(AutoFill, vec![length(40.0)])],
        grid_template_rows: vec![repeat(AutoFill, vec![length(20.0)])],
        ..Default::default()
    };
    let preferred_size = grid_style.size.map(|s| s.into_option());
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 3);
    assert_eq!(row_count, 4);
    assert_eq!(auto_col_reps, 3);
    assert_eq!(auto_row_reps, 4);
}

#[test]
fn explicit_grid_sizing_auto_fill_non_exact_fit() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        size: Size { width: length(140.0), height: length(90.0) },
        grid_template_columns: vec![repeat(AutoFill, vec![length(40.0)])],
        grid_template_rows: vec![repeat(AutoFill, vec![length(20.0)])],
        ..Default::default()
    };
    let preferred_size = grid_style.size.map(|s| s.into_option());
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 3);
    assert_eq!(row_count, 4);
    assert_eq!(auto_col_reps, 3);
    assert_eq!(auto_row_reps, 4);
}

#[test]
fn explicit_grid_sizing_auto_fill_min_size_exact_fit() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        min_size: Size { width: length(120.0), height: length(80.0) },
        grid_template_columns: vec![repeat(AutoFill, vec![length(40.0)])],
        grid_template_rows: vec![repeat(AutoFill, vec![length(20.0)])],
        ..Default::default()
    };
    let inner_container_size = Size { width: Some(120.0), height: Some(80.0) };
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        inner_container_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MinRepetitionsThatDoOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        inner_container_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MinRepetitionsThatDoOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 3);
    assert_eq!(row_count, 4);
    assert_eq!(auto_col_reps, 3);
    assert_eq!(auto_row_reps, 4);
}

#[test]
fn explicit_grid_sizing_auto_fill_min_size_non_exact_fit() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        min_size: Size { width: length(140.0), height: length(90.0) },
        grid_template_columns: vec![repeat(AutoFill, vec![length(40.0)])],
        grid_template_rows: vec![repeat(AutoFill, vec![length(20.0)])],
        ..Default::default()
    };
    let inner_container_size = Size { width: Some(140.0), height: Some(90.0) };
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        inner_container_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MinRepetitionsThatDoOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        inner_container_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MinRepetitionsThatDoOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 4);
    assert_eq!(row_count, 5);
    assert_eq!(auto_col_reps, 4);
    assert_eq!(auto_row_reps, 5);
}

#[test]
fn explicit_grid_sizing_auto_fill_multiple_repeated_tracks() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        size: Size { width: length(140.0), height: length(100.0) },
        grid_template_columns: vec![repeat(AutoFill, vec![length(40.0), length(20.0)])],
        grid_template_rows: vec![repeat(AutoFill, vec![length(20.0), length(10.0)])],
        ..Default::default()
    };
    let preferred_size = grid_style.size.map(|s| s.into_option());
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 4); // 2 repetitions * 2 repeated tracks = 4 tracks in total
    assert_eq!(row_count, 6); // 3 repetitions * 2 repeated tracks = 4 tracks in total
    assert_eq!(auto_col_reps, 2);
    assert_eq!(auto_row_reps, 3);
}

#[test]
fn explicit_grid_sizing_auto_fill_gap() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        size: Size { width: length(140.0), height: length(100.0) },
        grid_template_columns: vec![repeat(AutoFill, vec![length(40.0)])],
        grid_template_rows: vec![repeat(AutoFill, vec![length(20.0)])],
        gap: length(20.0),
        ..Default::default()
    };
    let preferred_size = grid_style.size.map(|s| s.into_option());
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 2); // 2 tracks + 1 gap
    assert_eq!(row_count, 3); // 3 tracks + 2 gaps
    assert_eq!(auto_col_reps, 2);
    assert_eq!(auto_row_reps, 3);
}

#[test]
fn explicit_grid_sizing_no_defined_size() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        grid_template_columns: vec![repeat(AutoFill, vec![length(40.0), percent(0.5), length(20.0)])],
        grid_template_rows: vec![repeat(AutoFill, vec![length(20.0)])],
        gap: length(20.0),
        ..Default::default()
    };
    let preferred_size = grid_style.size.map(|s| s.into_option());
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MinRepetitionsThatDoOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MinRepetitionsThatDoOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 3);
    assert_eq!(row_count, 1);
    assert_eq!(auto_col_reps, 1);
    assert_eq!(auto_row_reps, 1);
}

#[test]
fn explicit_grid_sizing_mix_repeated_and_non_repeated() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        size: Size { width: length(140.0), height: length(100.0) },
        grid_template_columns: vec![length(20.0), repeat(AutoFill, vec![length(40.0)])],
        grid_template_rows: vec![length(40.0), repeat(AutoFill, vec![length(20.0)])],
        gap: length(20.0),
        ..Default::default()
    };
    let preferred_size = grid_style.size.map(|s| s.into_option());
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        preferred_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 3); // 3 tracks + 2 gaps
    assert_eq!(row_count, 2); // 2 tracks + 1 gap
    assert_eq!(auto_col_reps, 2);
    assert_eq!(auto_row_reps, 1);
}

#[test]
fn explicit_grid_sizing_mix_with_padding() {
    use RepetitionCount::AutoFill;
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        size: Size { width: length(120.0), height: length(120.0) },
        padding: Rect { left: length(10.0), right: length(10.0), top: length(20.0), bottom: length(20.0) },
        grid_template_columns: vec![repeat(AutoFill, vec![length(20.0)])],
        grid_template_rows: vec![repeat(AutoFill, vec![length(20.0)])],
        ..Default::default()
    };
    let inner_container_size = Size { width: Some(100.0), height: Some(80.0) };
    let (auto_col_reps, col_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        inner_container_size.get_abs(AbsoluteAxis::Horizontal),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    let (auto_row_reps, row_count) = compute_explicit_grid_size_in_axis(
        &grid_style,
        inner_container_size.get_abs(AbsoluteAxis::Vertical),
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Vertical,
    );
    assert_eq!(col_count, 5); // 40px horizontal padding
    assert_eq!(row_count, 4); // 20px vertical padding
    assert_eq!(auto_col_reps, 5);
    assert_eq!(auto_row_reps, 4);
}

#[test]
fn auto_repeat_clamping_preserves_template_source_order() {
    use RepetitionCount::{AutoFill, Count};

    let auto_repeat_first: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        grid_template_columns: vec![repeat(AutoFill, vec![length(2.0)]), repeat(Count(10_000), vec![length(37.0)])],
        ..Default::default()
    };
    let (repetitions, track_count) = compute_explicit_grid_size_in_axis(
        &auto_repeat_first,
        None,
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    assert_eq!((repetitions, track_count), (1, 10_000));
    let mut tracks = Vec::new();
    initialize_grid_tracks(
        &mut tracks,
        TrackCounts::from_raw(0, track_count, 0),
        &auto_repeat_first,
        AbsoluteAxis::Horizontal,
        repetitions,
        |_| false,
    );
    assert_eq!(tracks[1].min_track_sizing_function, MinTrackSizingFunction::from_length(2.0));
    assert_eq!(tracks[3].min_track_sizing_function, MinTrackSizingFunction::from_length(37.0));

    let auto_repeat_last: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        grid_template_columns: vec![repeat(Count(10_000), vec![length(37.0)]), repeat(AutoFill, vec![length(2.0)])],
        ..Default::default()
    };
    let (repetitions, track_count) = compute_explicit_grid_size_in_axis(
        &auto_repeat_last,
        None,
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    assert_eq!((repetitions, track_count), (0, 10_000));
}

#[test]
fn explicit_track_count_accumulation_saturates() {
    use RepetitionCount::{AutoFill, Count};

    let repeated_tracks = vec![length(1.0); 32_769];
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        grid_template_columns: vec![
            repeat(Count(u16::MAX), repeated_tracks.clone()),
            repeat(Count(u16::MAX), repeated_tracks),
            repeat(AutoFill, vec![length(1.0)]),
        ],
        ..Default::default()
    };
    let result = compute_explicit_grid_size_in_axis(
        &grid_style,
        None,
        AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        |_, _| 42.42,
        AbsoluteAxis::Horizontal,
    );
    assert_eq!(result, (0, 10_000));
}

#[test]
fn test_initialize_grid_tracks() {
    let minpx0 = MinTrackSizingFunction::from_length(0.0);
    let minpx20 = MinTrackSizingFunction::from_length(20.0);
    let minpx100 = MinTrackSizingFunction::from_length(100.0);

    let maxpx0 = MaxTrackSizingFunction::from_length(0.0);
    let maxpx20 = MaxTrackSizingFunction::from_length(20.0);
    let maxpx100 = MaxTrackSizingFunction::from_length(100.0);

    // Setup test
    let grid_style: Style<DefaultCheapStr> = Style {
        display: Display::Grid,
        gap: length(20.0),
        grid_template_columns: vec![length(100.0), minmax(length(100.0), fr(2.0)), fr(1.0)],
        grid_auto_columns: vec![auto(), length(100.0)],
        ..Default::default()
    };
    let track_counts = TrackCounts {
        negative_implicit: 3,
        explicit: grid_style.grid_template_columns.len() as u16,
        positive_implicit: 3,
    };

    // Call function
    let mut tracks = Vec::new();
    initialize_grid_tracks(&mut tracks, track_counts, &grid_style, AbsoluteAxis::Horizontal, 0, |_| false);

    // Assertions
    let expected = vec![
        // Gutter
        (GridTrackKind::Gutter, minpx0, maxpx0),
        // Negative implicit tracks
        (GridTrackKind::Track, minpx100, maxpx100),
        (GridTrackKind::Gutter, minpx20, maxpx20),
        (GridTrackKind::Track, auto(), auto()),
        (GridTrackKind::Gutter, minpx20, maxpx20),
        (GridTrackKind::Track, minpx100, maxpx100),
        (GridTrackKind::Gutter, minpx20, maxpx20),
        // Explicit tracks
        (GridTrackKind::Track, minpx100, maxpx100),
        (GridTrackKind::Gutter, minpx20, maxpx20),
        (GridTrackKind::Track, minpx100, MaxTrackSizingFunction::from_fr(2.0)), // Note: separate min-max functions
        (GridTrackKind::Gutter, minpx20, maxpx20),
        (GridTrackKind::Track, auto(), MaxTrackSizingFunction::from_fr(1.0)), // Note: min sizing function of flex sizing functions is AUTO
        (GridTrackKind::Gutter, minpx20, maxpx20),
        // Positive implicit tracks
        (GridTrackKind::Track, auto(), auto()),
        (GridTrackKind::Gutter, minpx20, maxpx20),
        (GridTrackKind::Track, minpx100, maxpx100),
        (GridTrackKind::Gutter, minpx20, maxpx20),
        (GridTrackKind::Track, auto(), auto()),
        (GridTrackKind::Gutter, minpx0, maxpx0),
    ];

    assert_eq!(tracks.len(), expected.len(), "Number of tracks doesn't match");

    for (idx, (actual, (kind, min, max))) in tracks.into_iter().zip(expected).enumerate() {
        assert_eq!(actual.kind, kind, "Track {idx} (0-based index)");
        assert_eq!(actual.min_track_sizing_function, min, "Track {idx} (0-based index)");
        assert_eq!(actual.max_track_sizing_function, max, "Track {idx} (0-based index)");
    }
}
