//! Frozen metadata belongs to each distinct facts payload, not each publication reader.

use super::super::retention_tests::{app_with_private_pools, App, Arc};
use super::*;
use crate::app::pane_publication::PaneView;
use sonicterm_grid::hyperlink::{Hyperlink, HyperlinkId};
use sonicterm_types::{retained_hash_table_bytes, ColorOverrides};
use std::mem::size_of;
use std::sync::atomic::AtomicUsize;

// One parser-owned gauge, including the Arc's strong and weak counters, after the first payload.
const HEADER: usize = 2 * size_of::<usize>() + size_of::<AtomicUsize>();

fn fixture() -> (App, u64) {
    let mut app = app_with_private_pools();
    let id = app.__test_seed_tab("facts");
    app.reconcile_pane_owners();
    (app, id)
}

// The workerless producer can fill the real replacement slot without adopting it immediately.
fn stage(pane: &mut PaneState) {
    pane.display_changed();
    pane.request_view(pane.display_key());
    assert!(pane.service_local_view());
    assert!(pane.publication.has_ready());
}

// These panes have no presented damage. Frozen row slots stay on the grid gauge and the registry
// retains its own strings. Neither is part of the additional bytes on the protocol ledger.
fn check(app: &mut App, id: u64, facts_bytes: usize) {
    let pane = app.registry.pane(id).unwrap();
    let measured = measure_pane(pane).unwrap();
    let owner = pane.owner.as_ref().unwrap().id();
    let parser = pane.parser.try_lock().unwrap();
    let grid = parser.grid();
    let regions = grid.retained_amount_by_region();
    assert_eq!(
        measured.grid_visible,
        add(regions.visible, grid.view_retention().retained_amount())
    );
    assert_eq!(measured.grid_history, regions.history);
    assert_eq!(measured.grid_alternate, regions.alternate);
    assert_eq!(measured.parser, ResourceAmount::default());
    assert_eq!(parser.retained_amount(), ResourceAmount::default());
    let links = ResourceAmount {
        bytes: parser.hyperlinks().retained_bytes(),
        items: parser.hyperlinks().len(),
    };
    assert_eq!(measured.hyperlinks, links);
    let persistent = parser.program_metadata_amount();
    drop(parser);
    let expected = add(persistent, ResourceAmount { bytes: facts_bytes, items: 0 });
    app.__test_charge_pane_owners();
    let ledger = app.governor.snapshot(owner).unwrap();
    let class = ResourceClass::ProtocolMetadata;
    let charged = ResourceAmount {
        bytes: ledger.owner_class_bytes[class],
        items: ledger.owner_class_items[class],
    };
    assert_eq!((measured.program_metadata, charged), (expected, add(links, expected)));
}

/// An empty title is present but owns no bytes. Neither it nor an ordinary blank view should
/// initialize a gauge; once initialized the header outlives the last nonempty payload.
#[test]
fn facts_charge_is_lazy_and_keeps_only_one_header_after_release() {
    let (mut app, id) = fixture();
    check(&mut app, id, 0);
    for (title, bytes) in [("", 0), ("x", HEADER + 1), ("", HEADER)] {
        let pane = app.registry.pane_mut(id).unwrap();
        pane.parser.lock().advance(format!("\x1b]2;{title}\x07").as_bytes());
        stage(pane);
        assert!(pane.adopt_display_view());
        assert_eq!(pane.display_view().unwrap().payload.facts.title(), Some(title));
        check(&mut app, id, bytes);
    }
}

/// A ready replacement and the committed payload own distinct copies even with identical text.
/// Reader clones, adoption and hiding do not free a live payload or charge it twice.
#[test]
fn facts_charge_follows_ready_commit_replacement_and_final_reader() {
    for size in [1, 64, 1024] {
        let (mut app, id) = fixture();
        let title = "t".repeat(size);
        let pane = app.registry.pane_mut(id).unwrap();
        pane.parser.lock().advance(format!("\x1b]2;{title}\x07").as_bytes());
        stage(pane);
        check(&mut app, id, HEADER + size);
        let pane = app.registry.pane_mut(id).unwrap();
        assert!(pane.adopt_display_view());
        assert!(!pane.publication.has_ready());
        let first = Arc::clone(pane.display_view().unwrap());
        let reader = Arc::clone(&first);
        check(&mut app, id, HEADER + size);
        stage(app.registry.pane_mut(id).unwrap());
        check(&mut app, id, HEADER + 2 * size);
        let pane = app.registry.pane_mut(id).unwrap();
        assert!(pane.adopt_display_view());
        let second = Arc::clone(pane.display_view().unwrap());
        let before = first.payload.facts.title().unwrap();
        let after = second.payload.facts.title().unwrap();
        assert_eq!((before, after), (title.as_str(), title.as_str()));
        assert_ne!(before.as_ptr(), after.as_ptr());
        pane.hide_display();
        drop(first);
        check(&mut app, id, HEADER + 2 * size);
        drop(reader);
        check(&mut app, id, HEADER + size);
        std::thread::spawn(move || drop(second)).join().unwrap();
        check(&mut app, id, HEADER);
    }
}

/// The alias owns one decoded path, the permissive prefix case owns two, and a bare
/// CurrentDir is display-only. Price strict strings by their actual frozen capacities.
#[test]
fn facts_charge_counts_only_owned_directory_buffers() {
    for (report, display, strict) in [
        ("7;file://remote.invalid/a%20b", "/a b", Some(("remote.invalid", "/a b"))),
        ("7;prefix/dir", "/dir", Some(("", "prefix/dir"))),
        ("1337;CurrentDir=/bare%20dir", "/bare%20dir", None),
    ] {
        let (mut app, id) = fixture();
        let pane = app.registry.pane_mut(id).unwrap();
        pane.parser.lock().advance(format!("\x1b]{report}\x07").as_bytes());
        stage(pane);
        assert!(pane.adopt_display_view());
        let facts = &pane.display_view().unwrap().payload.facts;
        assert_eq!(facts.cwd(), Some(display));
        let cwd = facts.osc7_cwd();
        assert_eq!(cwd.map(|dir| (dir.authority.as_str(), dir.path.as_str())), strict);
        let mut bytes = display.len();
        if let Some(dir) = cwd {
            let alias = dir.path == display;
            assert_eq!(dir.path.as_ptr() == facts.cwd().unwrap().as_ptr(), alias);
            bytes = dir.authority.capacity() + dir.path.capacity() + if alias { 0 } else { bytes };
        }
        check(&mut app, id, HEADER + bytes);
    }
}

/// Only the displayed link's table and tracking storage are new. Its URI and client id still
/// belong to the registry. Program records retain their item counts alongside the frozen bytes.
#[test]
fn facts_charge_counts_color_icon_and_link_table_without_shared_strings() {
    let (mut app, id) = fixture();
    let pane = app.registry.pane_mut(id).unwrap();
    pane.parser.lock().advance(
        b"\x1b]7501;state=error:msg=ZmFpbGVk\x07\x1b]1337;SetUserVar=name=dmFsdWU=\x07\
          \x1b]1;icon\x07\x1b]4;1;#123456\x07\x1b]8;id=shown;https://shown.invalid\x07abc\
          \x1b]8;;\x07\x1b]8;;https://unused.invalid\x07",
    );
    let persistent = pane.parser.lock().program_metadata_amount();
    assert_eq!(persistent.items, 2);
    check(&mut app, id, 0);
    let pane = app.registry.pane_mut(id).unwrap();
    stage(pane);
    assert!(pane.adopt_display_view());
    let view = &pane.display_view().unwrap().payload;
    let facts = &view.facts;
    assert_eq!(facts.icon_title(), Some("icon"));
    let parser = pane.parser.try_lock().unwrap();
    assert_eq!(parser.program_metadata_amount(), persistent);
    assert_eq!(facts.color_overrides().unwrap(), parser.color_overrides().unwrap());
    let shown = view.grid.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
    let link = facts.hyperlink(shown).unwrap();
    assert!(facts.hyperlink(parser.current_hyperlink().unwrap()).is_none());
    let live = parser.hyperlinks().lookup(shown).unwrap();
    assert!(Arc::ptr_eq(&live.uri, &link.uri));
    assert!(Arc::ptr_eq(live.id.as_ref().unwrap(), link.id.as_ref().unwrap()));
    drop(parser);
    let table = std::collections::HashMap::from([(shown, link.clone())]);
    let backing = retained_hash_table_bytes::<HyperlinkId, Hyperlink>(table.capacity());
    assert!(backing > 0);
    // Mirror one push into an empty index so its spare slots count on each platform.
    let mut index = Vec::new();
    let table_header = std::mem::size_of_val(&table) + 2 * size_of::<usize>();
    let table = Arc::new(table);
    index.push(Arc::downgrade(&table));
    let tracking = table_header + index.capacity() * std::mem::size_of_val(&index[0]);
    check(&mut app, id, HEADER + size_of::<ColorOverrides>() + "icon".len() + backing + tracking);
    app.registry.pane_mut(id).unwrap().hide_display();
    check(&mut app, id, HEADER);
}

/// Superseding an untaken ready view drops its buffer, not the committed payload. With no
/// external readers, hiding then releases both the replacement and the commit at once.
#[test]
fn facts_charge_superseded_ready_releases_only_its_own_bytes() {
    let (mut app, id) = fixture();
    let pane = app.registry.pane_mut(id).unwrap();
    pane.parser.lock().advance(b"\x1b]2;old\x07");
    stage(pane);
    assert!(pane.adopt_display_view());
    for title in ["pending", "newer replacement"] {
        let pane = app.registry.pane_mut(id).unwrap();
        pane.parser.lock().advance(format!("\x1b]2;{title}\x07").as_bytes());
        stage(pane);
        assert_eq!(pane.display_view().unwrap().payload.facts.title(), Some("old"));
        check(&mut app, id, HEADER + "old".len() + title.len());
    }
    app.registry.pane_mut(id).unwrap().hide_display();
    check(&mut app, id, HEADER);
}

/// A transferred pane must keep charging a detached reader under its destination owner, even
/// though the source window has revoked the display binding and released its own reference.
#[test]
fn facts_charge_moves_with_the_pane_not_the_window() {
    let (mut app, id) = fixture();
    let main = app.__test_main_window_id().unwrap();
    let child = app.__test_seed_child_window(&[]);
    let pane = app.registry.pane_mut(id).unwrap();
    pane.parser.lock().advance(b"\x1b]2;held\x07");
    stage(pane);
    assert!(pane.adopt_display_view());
    let reader = Arc::clone(pane.display_view().unwrap());
    let bytes = HEADER + "held".len();
    check(&mut app, id, bytes);
    let old = app.__test_pane_owner(main, id).unwrap();
    assert!(app.__test_move_pane_between_windows(main, child, id));
    let new = app.__test_pane_owner(child, id).unwrap();
    assert_ne!(old, new);
    assert!(!app.__test_owner_is_open(old));
    assert!(app.registry.pane(id).unwrap().display_view().is_none());
    let ledger = app.governor.snapshot(new).unwrap();
    assert_eq!(ledger.owner_class_bytes[ResourceClass::ProtocolMetadata], bytes);
    check(&mut app, id, bytes);
    drop(reader);
    check(&mut app, id, HEADER);
}

/// Withdraw demand inside a real producer build. The unpublishable payload must already be
/// charged before the request recheck, then release without a ready slot or notification.
#[test]
fn facts_charge_discarded_build_releases_without_publication() {
    let (mut app, id) = fixture();
    let pane = app.registry.pane_mut(id).unwrap();
    pane.parser.lock().advance(b"\x1b]2;discard\x07");
    pane.display_changed();
    pane.request_view(pane.display_key());
    let mut producer = pane.view_producer.try_recv().unwrap();
    let mut during = None;
    producer.service_viewport(
        0,
        |request| {
            let mut parser = pane.parser.try_lock().unwrap();
            let grid = parser.grid_mut().freeze_view(request.top);
            let facts = parser.display_facts(&grid);
            drop(parser);
            pane.hide_display();
            during = Some(measure_pane(pane).unwrap().program_metadata);
            Some(PaneView {
                grid,
                facts,
                viewport_top_abs: request.top,
                viewport_anchor: request.anchor,
                overlay: None,
                recovery_proof: None,
            })
        },
        || panic!("withdrawn demand must not notify"),
    );
    pane.return_producer.try_send(producer).expect("return producer");
    assert!(!pane.publication.has_ready());
    assert!(pane.display_view().is_none());
    assert_eq!(during, Some(ResourceAmount { bytes: HEADER + "discard".len(), items: 0 }));
    check(&mut app, id, HEADER);
}

/// An unterminated Kitty payload adds only capture bytes. Cancelling it cannot release or
/// report the title that a reader still holds after the pane has hidden its projection.
#[test]
fn facts_charge_survives_independent_capture_cancellation() {
    let (mut app, id) = fixture();
    let pool = Arc::clone(&app.capture_staging_pool);
    let pane = app.registry.pane_mut(id).unwrap();
    pane.parser.lock().advance(b"\x1b]2;held\x07");
    stage(pane);
    assert!(pane.adopt_display_view());
    let held = Arc::clone(pane.display_view().unwrap());
    pane.hide_display();
    let parser = Arc::clone(&pane.parser);
    let owner = pane.owner.as_ref().unwrap().id();
    let before = measure_pane(pane).unwrap();
    parser.lock().advance(b"\x1b_Gf=100;AAAA");
    assert_eq!(pool.live_captures(), 1);
    let capture = parser.lock().retained_amount();
    assert!(capture.bytes > 0);
    assert_eq!(capture.items, 1);
    assert_eq!(measure_pane(pane).unwrap(), PaneRetention { parser: capture, ..before });
    app.__test_charge_pane_owners();
    let ledger = app.governor.snapshot(owner).unwrap();
    assert_eq!(ledger.owner_class_bytes[ResourceClass::ParserCapture], capture.bytes);
    assert_eq!(parser.lock().cancel_capture(), capture.bytes);
    assert_eq!(pool.live_captures(), 0);
    assert_eq!(measure_pane(app.registry.pane(id).unwrap()).unwrap(), before);
    assert_eq!(held.payload.facts.title(), Some("held"));
    let bytes = HEADER + "held".len();
    assert_eq!(ledger.owner_class_bytes[ResourceClass::ProtocolMetadata], bytes);
    check(&mut app, id, bytes);
    let cleared = app.governor.snapshot(owner).unwrap();
    assert_eq!(cleared.owner_class_bytes[ResourceClass::ParserCapture], 0);
    drop(held);
    check(&mut app, id, HEADER);
}

/// The ready and committed tables share both clients and their URI. RIS removes the live
/// items, not the strings. A worker can keep the committed payload after both slots clear.
#[test]
fn frozen_links_protocol_charge_follows_ready_committed_and_worker_readers() {
    let (mut app, id) = fixture();
    let pane = app.registry.pane_mut(id).unwrap();
    let parser = Arc::clone(&pane.parser);
    parser.lock().advance(
        b"\x1b]8;id=alpha;https://shared.invalid/xy\x07abc\
          \x1b]8;id=beta;https://shared.invalid/xy\x07def\x1b]8;;\x07",
    );
    stage(pane);
    assert!(pane.adopt_display_view());
    let reader = Arc::clone(pane.display_view().unwrap());
    let first = reader.payload.grid.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
    let other = reader.payload.grid.row_at_abs(0).unwrap()[3].hyperlink().unwrap();
    let facts = &reader.payload.facts;
    assert_ne!(first, other);
    assert!(Arc::ptr_eq(
        &facts.hyperlink(first).unwrap().uri,
        &facts.hyperlink(other).unwrap().uri
    ));
    assert_eq!(parser.lock().hyperlinks().len(), 2);
    let single = parser.lock().display_facts_amount().bytes;
    stage(pane);
    let both = parser.lock().display_facts_amount().bytes;
    assert!(both > single);
    check(&mut app, id, both);
    let strings: usize = ["alpha", "beta", "https://shared.invalid/xy"]
        .iter()
        .map(|text| (2 * size_of::<usize>() + text.len()).next_multiple_of(8))
        .sum();
    parser.lock().advance(b"\x1bc");
    assert!(parser.lock().hyperlinks().is_empty());
    assert_eq!(parser.lock().hyperlinks().retained_bytes(), 0);
    check(&mut app, id, both + strings);
    app.registry.pane_mut(id).unwrap().hide_display();
    assert_eq!(facts.hyperlink(first).unwrap().id.as_deref(), Some("alpha"));
    check(&mut app, id, single + strings);
    std::thread::spawn(move || drop(reader)).join().unwrap();
    check(&mut app, id, HEADER);
}

/// Measure only the real warmed owner walk, not staging or ledger inspection. Many live
/// links must not fill displacement scratch; two displaced clients share one small set.
#[test]
fn frozen_links_warm_owner_walk_needs_no_live_or_small_displaced_scratch() {
    let count = |app: &mut App| {
        let counter = crate::lib_tests::CountAllocations::start();
        app.__test_charge_pane_owners();
        counter.count()
    };
    for link_count in [2, 65] {
        let (mut app, id) = fixture();
        let pane = app.registry.pane_mut(id).unwrap();
        let parser = Arc::clone(&pane.parser);
        for index in 0..link_count {
            parser
                .lock()
                .advance(format!("\x1b]8;id=client{index};https://shared.invalid\x07x").as_bytes());
        }
        stage(pane);
        assert!(pane.adopt_display_view());
        let view = &pane.display_view().unwrap().payload;
        let row = view.grid.row_at_abs(0).unwrap();
        assert!(row.len() >= link_count);
        for cell in row.iter().take(link_count) {
            assert!(view.facts.hyperlink(cell.hyperlink().unwrap()).is_some());
        }
        stage(pane);
        assert!(count(&mut app) > 0, "cold protocol reservations must allocate");
        let warm = |app: &mut App, live: usize| {
            assert_eq!(parser.lock().hyperlinks().len(), live);
            app.registry.pane_mut(id).unwrap().charged_at = None;
            let allocations = count(app);
            assert!(app.registry.pane(id).unwrap().charged_at.is_some());
            assert_eq!(allocations, 0, "link_count={link_count}, live={live}");
        };
        warm(&mut app, link_count);
        if link_count == 2 {
            parser.lock().advance(b"\x1bc");
            app.__test_charge_pane_owners();
            warm(&mut app, 0);
        }
    }
}
