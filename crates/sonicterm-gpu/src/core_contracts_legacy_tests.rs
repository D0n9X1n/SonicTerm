//! Descriptor storage and lifetime at the mutable-to-read-only frame boundary.

use super::super::core_tests::{striped_inline_image, OwningSource};
use super::*;
use crate::lib_tests::allocations_of;
use sonicterm_render_model::{BorrowedSource, CursorStyle, PaneRender};
use sonicterm_types::{ColorOverrides, DynamicColor};

/// Descending ids, distinct live grids and a middle active pane expose sorting and cross-pane
/// swaps. Snapshot only addresses and scalar facts so the oracle owns no extra image list.
fn measure_legacy_loan(count: u16) -> usize {
    let mut grids: Vec<_> = (0..count).map(|_| Grid::new(8, 4)).collect();
    let colors: Vec<_> = (0..count)
        .map(|slot| {
            let mut overrides = ColorOverrides::default();
            overrides.set_dynamic(DynamicColor::Foreground, Some((slot as u8, 40, 80)));
            overrides
        })
        .collect();
    let mut panes: Vec<_> = (0..count)
        .zip(&mut grids)
        .map(|(slot, grid)| {
            grid.scroll_up(2);
            let id = u64::from(count - slot);
            let mut image = striped_inline_image(1, 1);
            image.id = 100 + id;
            PaneRender {
                id,
                rect_px: PixelRect { x: 80 * i32::from(slot), y: i32::from(slot), w: 80, h: 60 },
                grid,
                viewport_top_abs: (slot % 3 != 2).then_some(u64::from(slot % 3)),
                is_active: slot == count / 2,
                cursor_style: if slot.is_multiple_of(2) {
                    CursorStyle::BarBlink
                } else {
                    CursorStyle::BlockSteady
                },
                is_broadcast_participant: slot % 3 == 1,
                scrollbar_alpha: f32::from(slot + 1) / 128.0,
                inline_images: Arc::new(if slot % 4 == 1 { vec![] } else { vec![image] }),
                inline_media_revision: (1_u64 << 48) + id,
                colors: (slot % 3 != 1).then_some(&colors[usize::from(slot)]),
            }
        })
        .collect();
    let expected: Vec<_> = panes
        .iter()
        .map(|pane| {
            (
                std::ptr::from_ref(&*pane.grid),
                Arc::downgrade(&pane.inline_images),
                pane.colors.map(std::ptr::from_ref),
                (pane.id, pane.rect_px, pane.viewport_top_abs, pane.is_active, pane.cursor_style),
                (pane.is_broadcast_participant, pane.scrollbar_alpha, pane.inline_media_revision),
            )
        })
        .collect();
    // An explicitly owned conversion must register an allocation for every nonempty input.
    let (owned, cold) = allocations_of(|| panes.iter().map(FramePane::from).collect::<Vec<_>>());
    assert_eq!(owned.len(), expected.len());
    assert_eq!(cold > 0, count != 0);
    drop(owned);

    let source = LegacySource(BorrowedSource(&mut panes));
    let mut callbacks = 0;
    let (returned, calls) = allocations_of(|| {
        source.lend(|read| {
            // The nested scope excludes all callback checks from the conversion count.
            allocations_of(|| {
                callbacks += 1;
                assert_eq!(read.len(), expected.len());
                for (pane, (grid, list, colors, layout, chrome)) in read.iter().zip(&expected) {
                    let GridRead::Live(live) = pane.grid else { panic!("expected live grid") };
                    assert_eq!(std::ptr::from_ref(live), *grid);
                    assert_eq!(pane.colors.map(std::ptr::from_ref), *colors);
                    assert_eq!(Arc::as_ptr(&pane.inline_images), list.as_ptr());
                    assert_eq!(list.strong_count(), 2, "source and descriptor only");
                    assert_eq!(
                        (
                            pane.id,
                            pane.rect_px,
                            pane.viewport_top_abs,
                            pane.is_active,
                            pane.cursor_style
                        ),
                        *layout
                    );
                    assert_eq!(
                        (
                            pane.is_broadcast_participant,
                            pane.scrollbar_alpha,
                            pane.inline_media_revision
                        ),
                        *chrome
                    );
                }
                read.len()
            })
            .0
        })
    });
    assert_eq!((callbacks, returned), (1, expected.len()));
    for (pane, (_, list, _, _, _)) in panes.iter().zip(&expected) {
        assert_eq!(Arc::as_ptr(&pane.inline_images), list.as_ptr());
        assert_eq!(list.strong_count(), 1, "descriptor dropped before lend returns");
    }
    calls
}

/// Even an empty direct loan invokes the callback once; neither short path needs heap storage.
#[test]
fn legacy_loan_empty_and_singleton_need_no_allocation() {
    assert_eq!([0, 1].map(measure_legacy_loan), [0; 2]);
}

/// Every split through the inline limit must convert without a second heap list.
#[test]
fn legacy_loan_splits_through_eight_need_no_allocation() {
    assert_eq!([2, 3, 4, 5, 6, 7, 8].map(measure_legacy_loan), [0; 7]);
}

/// Beyond the inline limit the whole ordered loan must fit in one allocation, without growth.
#[test]
fn legacy_loan_large_splits_spill_once() {
    assert_eq!([9, 32, 65].map(measure_legacy_loan), [1; 3]);
}

/// A panic inside assembly must release every temporary descriptor and its owning source on
/// both sides of the spill boundary. Only weak probes survive to observe complete teardown.
#[test]
fn legacy_loan_unwind_releases_descriptors_and_source() {
    use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
    for count in [1, 8, 9, 65] {
        let source = OwningSource {
            grids: (0..count).map(|_| Grid::new(8, 4)).collect(),
            log: Default::default(),
        };
        let log = source.log.clone();
        let mut lists = Vec::with_capacity(count);
        let failure = catch_unwind(AssertUnwindSafe(|| {
            LegacySource(source).lend::<()>(|read| {
                assert_eq!(*log.borrow(), ["lend"]);
                for pane in read {
                    assert_eq!(Arc::strong_count(&pane.inline_images), 2);
                    lists.push(Arc::downgrade(&pane.inline_images));
                }
                resume_unwind(Box::new("assembly unwind"));
            })
        }));
        assert_eq!(failure.unwrap_err().downcast_ref::<&str>(), Some(&"assembly unwind"));
        assert_eq!(*log.borrow(), ["lend", "drop"]);
        assert_eq!(lists.len(), count);
        assert!(lists.iter().all(|list| list.strong_count() == 0));
    }
}
