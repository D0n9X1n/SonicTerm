//! Behavior tests for the OSC 8 [`HyperlinkRegistry`].
//!
//! Covers tuple interning (`(id, uri)` as the dedup key), stable-id reuse for
//! repeat interns, distinct ids for differing id-or-uri, id → `Hyperlink`
//! lookup round-trips including the unknown-id miss, and the shared-string
//! structure and its per-allocation accounting.

use super::*;

#[test]
fn intern_dedups_same_key() {
    let mut registry = HyperlinkRegistry::new();
    let first = registry.intern(Some("x"), "https://example.com");
    let second = registry.intern(Some("x"), "https://example.com");
    assert_eq!(first, second, "same (id, uri) must return the same interned id");
    assert_eq!(registry.len(), 1);
    assert!(!registry.is_empty());
}

#[test]
fn intern_distinct_for_different_uri_or_id() {
    let mut registry = HyperlinkRegistry::new();
    let anonymous_a = registry.intern(None, "https://a.example");
    let anonymous_b = registry.intern(None, "https://b.example");
    let tagged_a = registry.intern(Some("id1"), "https://a.example");
    assert_ne!(anonymous_a, anonymous_b, "different uri => distinct id");
    assert_ne!(anonymous_a, tagged_a, "same uri but different client id => distinct id");
    assert_ne!(anonymous_b, tagged_a);
    assert_eq!(registry.len(), 3);
}

#[test]
fn intern_id_none_vs_some_are_distinct_keys() {
    // The dedup key is the full `(Option<id>, uri)` tuple: an anonymous
    // link and an id-tagged link to the same URI are different entries.
    let mut registry = HyperlinkRegistry::new();
    let anon = registry.intern(None, "https://example.com");
    let tagged = registry.intern(Some("1"), "https://example.com");
    assert_ne!(anon, tagged);
    assert_eq!(registry.len(), 2);
    // Re-interning each key still dedups to its own id.
    assert_eq!(anon, registry.intern(None, "https://example.com"));
    assert_eq!(tagged, registry.intern(Some("1"), "https://example.com"));
    assert_eq!(registry.len(), 2);
}

#[test]
fn lookup_roundtrip_preserves_id_and_uri() {
    let mut registry = HyperlinkRegistry::new();
    let hid = registry.intern(Some("k"), "https://example.com/path");
    let link = registry.lookup(hid).expect("interned link resolves");
    assert_eq!(link.id.as_deref(), Some("k"));
    assert_eq!(&*link.uri, "https://example.com/path");
}

#[test]
fn lookup_roundtrip_for_anonymous_link() {
    let mut registry = HyperlinkRegistry::new();
    let hid = registry.intern(None, "https://anon.example");
    let link = registry.lookup(hid).expect("interned link resolves");
    assert_eq!(link.id, None);
    assert_eq!(&*link.uri, "https://anon.example");
}

#[test]
fn lookup_unknown_returns_none() {
    let mut registry = HyperlinkRegistry::new();
    // Intern one link so the registry is non-empty, then probe a never-issued
    // id. `HyperlinkId::next()` counts up from 1, so `u64::MAX` is never issued.
    let real = registry.intern(Some("k"), "https://example.com");
    assert!(registry.lookup(HyperlinkId(u64::MAX)).is_none());
    assert!(registry.lookup(real).is_some());
}

#[test]
fn distinct_hyperlink_metadata_stays_bounded() {
    const LIMIT: usize = 16 * 1024;
    let mut registry = HyperlinkRegistry::new();
    for index in 0..(LIMIT + 100) {
        registry.intern(None, &format!("https://example.com/{index}"));
    }

    assert!(registry.len() <= LIMIT);
}

#[test]
fn oversized_hyperlink_fields_are_rejected() {
    let mut registry = HyperlinkRegistry::new();
    assert!(registry.try_intern(None, &"u".repeat(MAX_HYPERLINK_URI_BYTES + 1)).is_none());
    assert!(registry
        .try_intern(Some(&"i".repeat(MAX_HYPERLINK_CLIENT_ID_BYTES + 1)), "https://example.com")
        .is_none());
    assert!(registry.is_empty());
}

#[test]
fn hyperlink_string_bytes_stay_bounded() {
    let mut registry = HyperlinkRegistry::new();
    let uri_tail = "x".repeat(MAX_HYPERLINK_URI_BYTES - 32);
    for index in 0..MAX_HYPERLINKS {
        let _ = registry.intern(None, &format!("https://example.com/{index}/{uri_tail}"));
    }

    assert!(registry.retained_bytes <= MAX_HYPERLINK_METADATA_BYTES);
    assert!(registry.len() < MAX_HYPERLINKS, "byte budget should bind before count budget");
}

#[test]
fn empty_registry_reports_empty() {
    let registry = HyperlinkRegistry::new();
    assert!(registry.is_empty());
    assert_eq!(registry.len(), 0);
    assert!(registry.lookup(HyperlinkId(1)).is_none());
}

/// Reclaiming unreferenced entries reopens admission, not just memory.
///
/// `retained_bytes` is both the figure reported to a governor and the figure
/// [`HyperlinkRegistry::try_intern`] enforces against. A sweep that freed the
/// maps without decrementing it would release memory while leaving the
/// registry wedged — links would stay dead with the bytes already returned,
/// which is the most confusing possible outcome to diagnose.
#[test]
fn reclaiming_entries_restores_admission_headroom() {
    let mut registry = HyperlinkRegistry::new();
    let mut live = HashSet::new();

    // Fill to the count cap, keeping only every hundredth id live.
    for index in 0..MAX_HYPERLINKS {
        let hid = registry.intern(None, &format!("https://example.com/{index}"));
        if index % 100 == 0 {
            live.insert(hid);
        }
    }
    assert_eq!(registry.len(), MAX_HYPERLINKS, "precondition: the registry is full");
    assert!(
        registry.try_intern(None, "https://example.com/wedged").is_none(),
        "precondition: a full registry refuses new links"
    );
    let full_bytes = registry.retained_bytes();

    let freed = registry.retain_live(&live);

    assert_eq!(freed, MAX_HYPERLINKS - live.len(), "every unreferenced entry must be freed");
    assert_eq!(registry.len(), live.len());
    assert!(
        registry.retained_bytes() < full_bytes,
        "the enforced byte figure must fall: {} !< {full_bytes}",
        registry.retained_bytes()
    );
    assert!(
        registry.try_intern(None, "https://example.com/after-reclaim").is_some(),
        "reclaiming must reopen admission, not merely release memory"
    );
    for hid in &live {
        assert!(registry.lookup(*hid).is_some(), "a referenced link must survive the sweep");
    }
}

/// A swept registry re-interns a freed URI as a *new* id.
///
/// Both maps must be freed together. Dropping only `by_id` would leave the
/// `by_key` entry to hand back an id that no longer resolves, so `lookup`
/// would return `None` for a link the registry reported as interned.
#[test]
fn a_freed_uri_re_interns_to_a_working_id() {
    let mut registry = HyperlinkRegistry::new();
    let stale = registry.intern(None, "https://example.com/stale");
    let kept = registry.intern(None, "https://example.com/kept");

    let live: HashSet<HyperlinkId> = [kept].into_iter().collect();
    assert_eq!(registry.retain_live(&live), 1);
    assert!(registry.lookup(stale).is_none(), "the freed id must stop resolving");

    let reborn = registry.intern(None, "https://example.com/stale");
    assert_ne!(reborn, stale, "a re-interned URI must get a fresh id");
    assert_ne!(reborn, HyperlinkId(0), "re-interning must not return the invalid sentinel");
    assert_eq!(
        registry.lookup(reborn).map(|link| &*link.uri),
        Some("https://example.com/stale"),
        "the re-interned id must resolve to its URI"
    );
}

/// A sweep that frees nothing leaves the registry byte-for-byte unchanged.
#[test]
fn a_sweep_with_everything_live_changes_nothing() {
    let mut registry = HyperlinkRegistry::new();
    let live: HashSet<HyperlinkId> = (0..64)
        .map(|index| registry.intern(None, &format!("https://example.com/{index}")))
        .collect();
    let before_len = registry.len();
    let before_bytes = registry.retained_bytes();

    assert_eq!(registry.retain_live(&live), 0);
    assert_eq!(registry.len(), before_len);
    assert_eq!(registry.retained_bytes(), before_bytes);
}

/// `clear` returns the registry to exactly its constructed state.
#[test]
fn clear_returns_the_registry_to_empty() {
    let mut registry = HyperlinkRegistry::new();
    for index in 0..128 {
        registry.intern(None, &format!("https://example.com/{index}"));
    }

    registry.clear();

    assert!(registry.is_empty());
    assert_eq!(registry.len(), 0);
    assert_eq!(registry.retained_bytes(), 0, "clearing must zero the enforced byte figure");
    assert!(registry.try_intern(None, "https://example.com/after").is_some());
}

/// Rejections say which limit refused them, because the remedies differ.
///
/// All three paths returned a bare `None` before, so a caller could not tell
/// "no room right now" from "never". The parser sweeps the whole grid and
/// retries on a full registry; doing that for an oversized URI is an
/// `O(visible + scrollback)` walk that cannot change the answer, repeated per
/// link for as long as the shell keeps emitting them.
#[test]
fn rejections_report_which_limit_refused_them() {
    let mut registry = HyperlinkRegistry::new();

    // Oversized URI: no reclamation can ever admit it.
    let huge = "x".repeat(MAX_HYPERLINK_URI_BYTES + 1);
    assert_eq!(
        registry.intern_or_reject(None, &huge),
        Err(AdmissionRejection::ItemTooLarge),
        "an oversized URI must report a permanent rejection"
    );
    assert!(
        !AdmissionRejection::ItemTooLarge.is_retryable_after_reclaim(),
        "a permanently-rejected item must not invite a sweep"
    );

    // Oversized client id, same class.
    let huge_id = "i".repeat(MAX_HYPERLINK_CLIENT_ID_BYTES + 1);
    assert_eq!(
        registry.intern_or_reject(Some(&huge_id), "https://example.com/"),
        Err(AdmissionRejection::ItemTooLarge)
    );

    // Count limit: reclamation can relieve this one.
    for index in 0..MAX_HYPERLINKS {
        let _ = registry.intern(None, &format!("https://example.com/{index}"));
    }
    let full = registry.intern_or_reject(None, "https://example.com/one-more");
    assert_eq!(
        full,
        Err(AdmissionRejection::ItemCountLimit),
        "a full registry must report the count limit, not a size limit"
    );
    assert!(
        AdmissionRejection::ItemCountLimit.is_retryable_after_reclaim(),
        "a count limit is exactly what reclamation relieves"
    );
}

/// The byte budget is distinguishable from the count budget.
///
/// Both mean "full", but one is relieved by releasing a large entry and the
/// other by releasing any entry. Reporting them identically loses that.
#[test]
fn the_byte_budget_reports_itself_distinctly() {
    let mut registry = HyperlinkRegistry::new();
    let base = "https://example.com/".to_string() + &"x".repeat(MAX_HYPERLINK_URI_BYTES - 40);

    let mut rejection = None;
    for index in 0..30_000u32 {
        if let Err(reason) = registry.intern_or_reject(None, &format!("{base}{index:08}")) {
            rejection = Some(reason);
            break;
        }
    }

    assert_eq!(
        rejection,
        Some(AdmissionRejection::PerOwnerBudget),
        "maximum-length URIs must exhaust the byte budget before the count cap, \
         and must say so"
    );
    assert!(AdmissionRejection::PerOwnerBudget.is_retryable_after_reclaim());
}

/// Reason codes are stable strings, so an operator can grep across versions.
#[test]
fn reason_codes_are_stable_and_distinct() {
    use std::collections::HashSet;

    let all = [
        AdmissionRejection::ItemTooLarge,
        AdmissionRejection::PerOwnerBudget,
        AdmissionRejection::ProcessBudget,
        AdmissionRejection::ItemCountLimit,
        AdmissionRejection::Cancelled,
    ];
    let codes: HashSet<&str> = all.iter().map(|reason| reason.code()).collect();

    assert_eq!(codes.len(), all.len(), "every rejection must have a distinct code");
    assert_eq!(AdmissionRejection::ItemTooLarge.code(), "item_too_large");
    assert_eq!(AdmissionRejection::ProcessBudget.code(), "process_budget");
    for code in codes {
        assert!(
            code.chars().all(|character| character.is_ascii_lowercase() || character == '_'),
            "codes are grepped from logs, so they must stay snake_case: {code}"
        );
    }
}

// ---------------------------------------------------------------------------
// Table overhead
//
// `retained_bytes` counted the interned strings and not the two `HashMap`s
// holding them. That is not only a reporting defect: `try_intern` admits
// against this same figure, so an undercount admits past the cap rather than
// merely misreporting it.
// ---------------------------------------------------------------------------

/// The reported figure must track real heap, not just the strings.
///
/// Measured against a counting allocator at three sizes before this landed:
/// reported 983,040 against 4,718,624 actual — **4.80x** — because the two
/// `hashbrown` tables cost roughly 3.7 MB against 1.0 MB of strings.
#[test]
fn reported_bytes_include_the_tables_that_hold_the_strings() {
    let mut registry = HyperlinkRegistry::default();
    for index in 0..2_000u32 {
        registry.intern(None, &format!("https://example.com/a-path/{index}"));
    }

    let strings: usize = (0..2_000u32)
        .map(|index| arc_bytes(&format!("https://example.com/a-path/{index}")))
        .sum::<usize>();

    let reported = registry.retained_bytes();
    assert!(
        reported > strings,
        "reported {reported} does not exceed the {strings} bytes of strings alone; \
         the tables holding them are uncounted"
    );

    // The tables are the dominant term at this size, not a rounding correction.
    assert!(
        reported > strings * 2,
        "the table term must be material: reported {reported} against {strings} of strings"
    );
}

/// Admission must stop before the cap, judged on the figure it uses.
///
/// Necessary but **not sufficient**: with tables uncounted this also passed,
/// because the registry stopped at 8,388,244 against a cap of 8,388,608 —
/// compliant on the number it reports while holding ~4.7 MB more. The
/// heap-truth check that catches that lives in
/// `tests/hyperlink_heap_truth.rs`, which needs a crate-wide allocator.
#[test]
fn the_registry_stops_admitting_at_its_cap() {
    let mut registry = HyperlinkRegistry::default();
    let uri = "u".repeat(256);

    for index in 0..MAX_HYPERLINKS {
        if registry.try_intern(None, &format!("{uri}{index}")).is_none() {
            break;
        }
        assert!(
            registry.retained_bytes() <= MAX_HYPERLINK_METADATA_BYTES,
            "the registry passed its own cap at entry {index}: {} > {MAX_HYPERLINK_METADATA_BYTES}",
            registry.retained_bytes()
        );
    }

    assert!(!registry.is_empty(), "precondition: the registry admitted something");
    assert!(
        registry.retained_bytes() > MAX_HYPERLINK_METADATA_BYTES / 2,
        "the run must approach the cap, or this asserts nothing: {}",
        registry.retained_bytes()
    );
}

/// Freeing entries must return the table bytes, not only the string bytes.
///
/// `HashMap` does not shrink on removal, so a figure that decremented only the
/// strings would report a registry as empty while it still held ~934 KB of
/// table — a reported zero over real memory, which is the case a diagnostic
/// exists to prevent.
#[test]
fn clearing_returns_the_table_bytes_it_charged() {
    let mut registry = HyperlinkRegistry::default();
    for index in 0..4_000u32 {
        registry.intern(None, &format!("https://example.com/{index}"));
    }
    assert!(registry.retained_bytes() > 0, "precondition: the registry holds bytes");

    registry.clear();

    assert_eq!(registry.len(), 0, "clear must empty the registry");
    assert_eq!(
        registry.retained_bytes(),
        0,
        "a registry reporting zero must hold zero — including its tables"
    );

    // And it must still work afterwards.
    let id = registry.try_intern(None, "https://example.com/after-clear");
    assert!(id.is_some(), "the registry must still admit after a clear");
}

/// A sweep must return table bytes proportionally.
#[test]
fn retaining_a_subset_returns_the_freed_entries_table_bytes() {
    let mut registry = HyperlinkRegistry::default();
    let mut ids = Vec::new();
    for index in 0..4_000u32 {
        if let Some(id) = registry.try_intern(None, &format!("https://example.com/{index}")) {
            ids.push(id);
        }
    }
    let full = registry.retained_bytes();

    // Keep a tenth.
    let live: std::collections::HashSet<_> = ids.iter().take(400).copied().collect();
    registry.retain_live(&live);

    let after = registry.retained_bytes();
    assert!(
        after < full / 2,
        "keeping a tenth of the entries must return most of the bytes: {after} against {full}"
    );
    assert_eq!(registry.len(), live.len(), "the surviving entries must be exactly the live set");
}

// ---------------------------------------------------------------------------
// Shared strings
//
// Each distinct URI is one `Arc<str>` shared by the lookup table and every
// link that uses it, and each client id under it is one more. The figure is
// charged per allocation, so many client ids on one long URI cost the URI once.
// ---------------------------------------------------------------------------

/// The lookup table and the id table share each string: the URI `Arc` behind `by_uri` is the
/// one in the link, and so is the client id behind `by_client`.
#[test]
fn both_maps_share_each_uri_and_client_id_allocation() {
    let mut registry = HyperlinkRegistry::new();
    let hid = registry.intern(Some("client"), "https://example.com/shared");
    let link = registry.lookup(hid).expect("interned link resolves");
    let (uri_key, entry) =
        registry.by_uri.get_key_value("https://example.com/shared").expect("URI entry");
    assert!(Arc::ptr_eq(uri_key, &link.uri));
    let (client_key, client_hid) = entry.by_client.get_key_value("client").expect("client id");
    assert_eq!(*client_hid, hid);
    assert!(Arc::ptr_eq(client_key, link.id.as_ref().expect("client id on the link")));
}

/// `(None, u)`, `(a, u)`, `(b, u)` and `(a, v)` are four links: each gets its own id, re-interning
/// returns that id, and each id resolves to its own client id and URI.
#[test]
fn four_keys_on_two_uris_get_distinct_ids_that_resolve_both_ways() {
    let mut registry = HyperlinkRegistry::new();
    let keys = [
        (None, "https://u.example"),
        (Some("a"), "https://u.example"),
        (Some("b"), "https://u.example"),
        (Some("a"), "https://v.example"),
    ];
    let ids: Vec<HyperlinkId> = keys.iter().map(|(id, uri)| registry.intern(*id, uri)).collect();
    let distinct: HashSet<HyperlinkId> = ids.iter().copied().collect();
    assert_eq!(distinct.len(), 4);
    assert_eq!(registry.by_uri.len(), 2, "two URIs, two shared allocations");
    for ((id, uri), hid) in keys.iter().zip(&ids) {
        assert_eq!(registry.intern(*id, uri), *hid, "re-interning returns the same id");
        let link = registry.lookup(*hid).expect("each id resolves");
        assert_eq!(link.id.as_deref(), *id);
        assert_eq!(&*link.uri, *uri);
    }
}

/// One URI holds every client id up to the count cap, each resolving to its own id, and the next
/// distinct id is refused by the count cap, not the byte budget.
#[test]
fn one_uri_holds_every_client_id_up_to_the_count_cap() {
    let mut registry = HyperlinkRegistry::new();
    let uri = "https://example.com/one";
    let ids: Vec<HyperlinkId> = (0..MAX_HYPERLINKS)
        .map(|index| {
            registry.intern_or_reject(Some(&format!("id-{index}")), uri).expect("admitted")
        })
        .collect();
    for (index, hid) in ids.iter().enumerate() {
        let client_id = format!("id-{index}");
        assert_eq!(registry.intern(Some(&client_id), uri), *hid);
        assert_eq!(registry.lookup(*hid).and_then(|link| link.id.as_deref()), Some(&*client_id));
    }
    assert_eq!(
        registry.intern_or_reject(Some("one-more"), uri),
        Err(AdmissionRejection::ItemCountLimit)
    );
}

/// The string figure is one allocation per distinct URI plus one per `(uri, id)` client id: a
/// thousand client ids on one 8 KiB URI charge the URI once and are all admitted.
#[test]
fn many_client_ids_on_one_long_uri_charge_the_uri_once() {
    let mut registry = HyperlinkRegistry::new();
    let uri = format!("https://example.com/{}", "x".repeat(MAX_HYPERLINK_URI_BYTES - 32));
    let client_ids: Vec<String> = (0..1_000).map(|index| format!("client-{index}")).collect();
    for client_id in &client_ids {
        assert!(registry.try_intern(Some(client_id), &uri).is_some(), "{client_id} admitted");
    }
    let expected =
        arc_bytes(&uri) + client_ids.iter().map(|client_id| arc_bytes(client_id)).sum::<usize>();
    assert_eq!(registry.retained_bytes, expected);
    assert!(registry.retained_bytes() < MAX_HYPERLINK_METADATA_BYTES / 8);
}

/// The same client-id text under two URIs is two allocations, so it is charged twice.
#[test]
fn the_same_client_id_under_two_uris_is_charged_twice() {
    let mut registry = HyperlinkRegistry::new();
    let client_id = "shared-id";
    registry.intern(Some(client_id), "https://u.example");
    let after_first = registry.retained_bytes;
    registry.intern(Some(client_id), "https://v.example");
    assert_eq!(
        registry.retained_bytes - after_first,
        arc_bytes(client_id) + arc_bytes("https://v.example")
    );
    assert_eq!(after_first, arc_bytes(client_id) + arc_bytes("https://u.example"));
}

/// Reclaiming keeps a URI charged while any link uses it and refunds it with the last one; the
/// inner-table figure is read from the surviving table's capacity after the sweep has shrunk it.
#[test]
fn reclaiming_refunds_a_uri_only_with_its_last_reference() {
    let mut registry = HyperlinkRegistry::new();
    let uri = "https://example.com/reclaimed";
    let ids: Vec<HyperlinkId> =
        (0..1_000).map(|index| registry.intern(Some(&format!("id-{index}")), uri)).collect();
    let keep: HashSet<HyperlinkId> = [ids[7]].into_iter().collect();

    assert_eq!(registry.retain_live(&keep), 999);
    let entry = registry.by_uri.get(uri).expect("the URI survives with one link");
    assert!(entry.by_client.capacity() < 16, "the sweep shrank the inner table");
    assert_eq!(registry.inner_table_bytes, client_table_bytes(entry.by_client.capacity()));
    assert_eq!(registry.retained_bytes, arc_bytes(uri) + arc_bytes("id-7"));

    assert_eq!(registry.retain_live(&HashSet::new()), 1);
    assert!(registry.by_uri.is_empty());
    assert_eq!(registry.retained_bytes(), HyperlinkRegistry::new().retained_bytes());
}

/// After a sweep shrinks a large inner table, the headroom it held is admitted again: the registry
/// fills to within one entry of the cap, past where a figure still charging the old capacity
/// would have stopped.
#[test]
fn a_shrunk_inner_table_returns_its_admission_headroom() {
    let mut registry = HyperlinkRegistry::new();
    let uri = "https://example.com/wide";
    let ids: Vec<HyperlinkId> = (0..MAX_HYPERLINKS)
        .map(|index| registry.intern(Some(&format!("id-{index}")), uri))
        .collect();
    let stale_inner = registry.inner_table_bytes;
    let keep: HashSet<HyperlinkId> = [ids[0]].into_iter().collect();
    registry.retain_live(&keep);
    let shrunk_inner = registry.inner_table_bytes;
    assert!(stale_inner > shrunk_inner + 256 * 1024, "precondition: the sweep released table");

    let long = "y".repeat(MAX_HYPERLINK_URI_BYTES - 32);
    let mut index = 0u32;
    while registry.try_intern(None, &format!("https://example.com/{index:08}/{long}")).is_some() {
        index += 1;
    }
    let admitted = registry.retained_bytes();
    assert!(admitted <= MAX_HYPERLINK_METADATA_BYTES);
    assert!(
        admitted + stale_inner - shrunk_inner > MAX_HYPERLINK_METADATA_BYTES,
        "admitted {admitted}: a stale inner-table figure would have refused part of it"
    );
}

/// `source` with every comment and every string or character literal's contents replaced by spaces,
/// so a scan sees only code. Line breaks are kept; a lifetime is code.
fn code_only(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let blank = |character: char| if character == '\n' { '\n' } else { ' ' };
    let mut out = String::with_capacity(source.len());
    let mut index = 0;
    while index < chars.len() {
        let current = chars[index];
        let next = chars.get(index + 1).copied();
        let previous_is_ident =
            index > 0 && (chars[index - 1].is_alphanumeric() || chars[index - 1] == '_');
        if current == '/' && next == Some('/') {
            while index < chars.len() && chars[index] != '\n' {
                out.push(' ');
                index += 1;
            }
        } else if current == '/' && next == Some('*') {
            let mut depth = 0usize;
            while index < chars.len() {
                if chars[index] == '/' && chars.get(index + 1) == Some(&'*') {
                    depth += 1;
                    out.push_str("  ");
                    index += 2;
                } else if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                    depth -= 1;
                    out.push_str("  ");
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    out.push(blank(chars[index]));
                    index += 1;
                }
            }
        } else if current == 'r' && !previous_is_ident && matches!(next, Some('"') | Some('#')) {
            // A raw string: `r`, its hashes and quote, then everything up to the quote and hashes.
            let mut hashes = 0;
            let mut cursor = index + 1;
            while chars.get(cursor) == Some(&'#') {
                hashes += 1;
                cursor += 1;
            }
            if chars.get(cursor) != Some(&'"') {
                out.push(current);
                index += 1;
                continue;
            }
            out.extend(&chars[index..=cursor]);
            index = cursor + 1;
            let closing: String =
                std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
            while index < chars.len()
                && !chars[index..].iter().collect::<String>().starts_with(&closing)
            {
                out.push(blank(chars[index]));
                index += 1;
            }
            out.push_str(&closing);
            index += closing.chars().count();
        } else if current == '"' {
            out.push('"');
            index += 1;
            while index < chars.len() && chars[index] != '"' {
                if chars[index] == '\\' {
                    out.push(' ');
                    index += 1;
                }
                if index < chars.len() {
                    out.push(blank(chars[index]));
                    index += 1;
                }
            }
            out.push('"');
            index += 1;
        } else if current == '\'' && (next == Some('\\') || chars.get(index + 2) == Some(&'\'')) {
            // A character literal (a lifetime has no closing quote two places on).
            out.push('\'');
            index += 1;
            while index < chars.len() && chars[index] != '\'' {
                if chars[index] == '\\' {
                    out.push(' ');
                    index += 1;
                }
                out.push(' ');
                index += 1;
            }
            out.push('\'');
            index += 1;
        } else {
            out.push(current);
            index += 1;
        }
    }
    out
}

/// The identifiers and keywords in `code`, in order.
fn identifiers(code: &str) -> Vec<&str> {
    code.split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .filter(|token| !token.is_empty())
        .collect()
}

/// The body, braces included, of every function named `name` in `code`.
fn function_bodies<'code>(code: &'code str, name: &str) -> Vec<&'code str> {
    let pattern = format!("fn {name}");
    let is_ident = |character: char| character.is_alphanumeric() || character == '_';
    let mut bodies = Vec::new();
    let mut from = 0;
    while let Some(found) = code[from..].find(&pattern) {
        let start = from + found;
        from = start + pattern.len();
        if code[from..].chars().next().is_some_and(is_ident)
            || code[..start].chars().next_back().is_some_and(is_ident)
        {
            continue;
        }
        let Some(open) = code[from..].find('{') else { break };
        let open = from + open;
        let mut depth = 0usize;
        for (offset, character) in code[open..].char_indices() {
            match character {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        bodies.push(&code[open..=open + offset]);
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    bodies
}

/// The scanner sees code only: a call or keyword inside a comment, a string or a character literal
/// is blanked, while the same text as code, and a lifetime, survive.
#[test]
fn the_source_scanner_blanks_comments_and_literals() {
    let source = "let text = \".iter() for\"; // .find(x) while\nlet lead = '{'; /* .any( */ fn \
                  keep<'a>(items: &'a [u8]) { items.iter(); }";
    let code = code_only(source);
    assert_eq!(code.chars().count(), source.chars().count(), "positions are kept");
    for hidden in [".find(", "while", ".any(", "for\""] {
        assert!(!code.contains(hidden), "{hidden} is blanked in {code:?}");
    }
    assert!(code.contains("items.iter()") && code.contains("<'a>"), "{code:?}");
    assert_eq!(code.matches(".iter(").count(), 1);
    assert_eq!(function_bodies(&code, "keep"), ["{ items.iter(); }"]);
}

/// Interning and lookup never search entries: `intern_or_reject`, `interned_id`, `lookup` and every
/// function in this file they reach, with comments and literals blanked, hold no iterator search
/// and no loop. Also, `retain_live` shrinks every table before it recomputes the inner-table figure.
#[test]
fn the_lookup_path_has_no_linear_search() {
    let code = code_only(&include_str!("hyperlink.rs").replace("\r\n", "\n"));
    let tokens = identifiers(&code);
    let defined: HashSet<&str> =
        tokens.windows(2).filter(|pair| pair[0] == "fn").map(|pair| pair[1]).collect();
    let searches = [
        ".iter(",
        ".iter_mut(",
        ".into_iter(",
        ".find(",
        ".position(",
        ".any(",
        ".all(",
        ".keys(",
        ".values(",
        ".values_mut(",
        ".filter(",
        ".drain(",
    ];
    let mut pending = vec!["intern_or_reject", "interned_id", "lookup"];
    let mut visited = HashSet::new();
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        let bodies = function_bodies(&code, name);
        assert!(!bodies.is_empty(), "{name} is defined in hyperlink.rs");
        for body in bodies {
            let compact: String =
                body.chars().filter(|character| !character.is_whitespace()).collect();
            for search in searches {
                assert!(!compact.contains(search), "{name} searches entries with {search}");
            }
            let words = identifiers(body);
            for keyword in ["for", "while", "loop"] {
                assert!(!words.contains(&keyword), "{name} loops with {keyword}");
            }
            pending.extend(words.into_iter().filter(|word| defined.contains(word)));
        }
    }
    for reached in
        ["interned_id", "insert_growth", "growth_bytes", "capacity_after_insert", "table_bytes"]
    {
        assert!(visited.contains(reached), "the scan reaches {reached}: {visited:?}");
    }

    let retain = function_bodies(&code, "retain_live").concat();
    let last_shrink = retain.rfind("shrink_to_fit").expect("retain_live shrinks");
    let recompute = retain.find("self.inner_table_bytes =").expect("retain_live recomputes");
    assert!(last_shrink < recompute, "the figure must be read after the tables shrink");
}

// ---------------------------------------------------------------------------
// Table growth at admission
//
// A new link can grow up to three tables. Admission must charge that growth
// before it changes anything, or a registry near the cap admits a link whose
// table growth carries it past the cap.
// ---------------------------------------------------------------------------

/// Client ids that exactly fill a client table's capacity: 14,336 is 7/8 of 16,384 buckets.
const FULL_CLIENT_TABLE: usize = 14_336;

/// A registry whose `"shared"` URI has a full client table and whose remaining budget is filled
/// with distinct 8 KiB anonymous URIs until the next one is refused.
fn registry_at_the_cap_with_a_full_client_table() -> HyperlinkRegistry {
    let mut registry = HyperlinkRegistry::new();
    for index in 0..FULL_CLIENT_TABLE {
        let client_id = format!("id-{index:05}");
        assert!(registry.try_intern(Some(&client_id), "shared").is_some(), "{client_id}");
    }
    let long = "u".repeat(MAX_HYPERLINK_URI_BYTES - 16);
    let mut index = 0u32;
    while registry.try_intern(None, &format!("{index:08}{long}")).is_some() {
        index += 1;
    }
    registry
}

/// The reviewer's boundary: one more client id under a URI whose client table is full needs only
/// 24 bytes of string but grows the table by about 400 KB. With the registry filled to the cap it
/// must be refused, leaving the figure within the cap and the registry unchanged; admitting it put
/// retention about 400 KB over the cap.
#[test]
fn a_client_id_whose_table_growth_would_pass_the_cap_is_refused() {
    let mut registry = registry_at_the_cap_with_a_full_client_table();
    let entry = registry.by_uri.get("shared").expect("the shared URI");
    assert_eq!(
        (entry.by_client.len(), entry.by_client.capacity()),
        (FULL_CLIENT_TABLE, FULL_CLIENT_TABLE),
        "precondition: the client table is exactly full"
    );
    let headroom = MAX_HYPERLINK_METADATA_BYTES - registry.retained_bytes();
    let next_id = format!("id-{FULL_CLIENT_TABLE:05}");
    assert!(
        headroom >= next_id.len() + 16 + 8,
        "precondition: the string alone fits ({headroom} B of headroom)"
    );
    let (len, retained, ids) =
        (registry.len(), registry.retained_bytes(), registry.by_id.capacity());

    assert_eq!(
        registry.intern_or_reject(Some(&next_id), "shared"),
        Err(AdmissionRejection::PerOwnerBudget),
        "the table growth must be charged"
    );
    assert!(registry.retained_bytes() <= MAX_HYPERLINK_METADATA_BYTES);
    assert_eq!((registry.len(), registry.retained_bytes()), (len, retained), "nothing changed");
    assert_eq!(registry.by_id.capacity(), ids);
    let entry = registry.by_uri.get("shared").expect("the shared URI");
    assert_eq!(entry.by_client.capacity(), FULL_CLIENT_TABLE, "the client table did not grow");
}

/// The growth formula is the standard `HashMap`'s: for each of the registry's three key/value
/// types, inserting new keys one at a time from empty to 40,000 entries moves `capacity()` exactly
/// as `capacity_after_insert` predicts, and so does inserting into a table rebuilt by `collect`.
#[test]
fn capacity_after_insert_matches_the_standard_hash_map() {
    fn check<Key: std::hash::Hash + Eq, Value>(make: impl Fn(usize) -> (Key, Value), name: &str) {
        let mut table: HashMap<Key, Value> = HashMap::new();
        for index in 0..40_000 {
            let predicted = capacity_after_insert(table.len(), table.capacity());
            let (key, value) = make(index);
            table.insert(key, value);
            assert_eq!(table.capacity(), predicted, "{name} after {} inserts", index + 1);
        }
        for kept in [1usize, 3, 7, 13, 100, 1_000, 14_336] {
            let mut rebuilt: HashMap<Key, Value> =
                table.drain().take(kept).collect::<Vec<_>>().into_iter().collect();
            rebuilt.shrink_to_fit();
            let predicted = capacity_after_insert(rebuilt.len(), rebuilt.capacity());
            let (key, value) = make(1_000_000 + kept);
            rebuilt.insert(key, value);
            assert_eq!(rebuilt.capacity(), predicted, "{name} rebuilt with {kept}");
            table = rebuilt;
            for index in 0..40_000 {
                let (key, value) = make(2_000_000 + kept * 100_000 + index);
                table.insert(key, value);
            }
        }
    }
    check(
        |index| (HyperlinkId(index as u64), Hyperlink { id: None, uri: Arc::from("u") }),
        "by_id",
    );
    check(|index| (Arc::<str>::from(index.to_string()), UriEntry::default()), "by_uri");
    check(|index| (Arc::<str>::from(index.to_string()), HyperlinkId(index as u64)), "by_client");
}

/// No admission takes the figure past the cap: a mixed stream of client ids under a few URIs and
/// anonymous URIs of varied length, with a reclaim halfway, keeps `retained_bytes()` within the cap
/// after every call, and every refusal leaves the figure unchanged.
#[test]
fn no_admission_takes_the_figure_past_the_cap() {
    let mut registry = HyperlinkRegistry::new();
    let mut kept = HashSet::new();
    for index in 0..30_000usize {
        if index == 15_000 {
            registry.retain_live(&kept);
        }
        let before = registry.retained_bytes();
        let outcome = if index % 3 == 0 {
            let uri = format!("{index}{}", "v".repeat(2_000 + (index * 37) % 6_000));
            registry.intern_or_reject(None, &uri)
        } else {
            registry.intern_or_reject(
                Some(&format!("client-{index}")),
                &format!("shared-{}", index % 4),
            )
        };
        assert!(registry.retained_bytes() <= MAX_HYPERLINK_METADATA_BYTES, "after link {index}");
        match outcome {
            Ok(hid) if index % 5 == 0 => {
                kept.insert(hid);
            }
            Ok(_) => {}
            Err(_) => assert_eq!(registry.retained_bytes(), before, "a refusal changes nothing"),
        }
    }
}

thread_local! {
    // Count the actual URI-key lookup on this thread, not visits to frozen handles.
    pub(super) static URI_FALLBACKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Four frozen tables share every allocation. Live handles need only numeric lookups;
/// a missing handle needs one URI check per allocation per sample, even on a registry hit.
#[test]
fn frozen_links_uri_fallback_once_per_allocation_per_sample() {
    let mut registry = HyperlinkRegistry::new();
    let uri = format!("https://shared.invalid{}", "x".repeat(8_000));
    let mut clients = 0;
    let mut held = Vec::new();
    for index in 0..512 {
        let client = format!("client-{index}");
        let hid = registry.intern_or_reject(Some(&client), &uri).unwrap();
        let link = registry.lookup(hid).unwrap().clone();
        clients += arc_bytes(&client);
        held.push((hid, link));
    }
    let original = &held[0].1.uri;
    assert!(held.iter().all(|(_, link)| Arc::ptr_eq(original, &link.uri)));
    let sample = |registry: &HyperlinkRegistry, expected: usize| {
        let mut seen = HashSet::new();
        let mut bytes = 0;
        URI_FALLBACKS.set(0);
        for _ in 0..4 {
            for (hid, link) in &held {
                bytes += registry
                    .displaced_string_bytes(*hid, link, |text| seen.insert(text.as_ptr().addr()));
            }
        }
        let checks = URI_FALLBACKS.replace(0);
        assert_eq!(bytes, expected);
        checks
    };
    let live = sample(&registry, 0);
    // An unseen anonymous handle keeps only the URI live after all named handles retire.
    let survivor = registry.intern_or_reject(None, &uri).unwrap();
    assert_eq!(registry.retain_live(&HashSet::from([survivor])), held.len());
    assert!(Arc::ptr_eq(original, &registry.lookup(survivor).unwrap().uri));
    let partial = sample(&registry, clients);
    registry.clear();
    let all_strings = clients + arc_bytes(&uri);
    let retired = sample(&registry, all_strings);
    let fresh = registry.intern_or_reject(Some("client-0"), &uri).unwrap();
    let replacement = registry.lookup(fresh).unwrap();
    assert_eq!(replacement, &held[0].1);
    assert!(!Arc::ptr_eq(original, &replacement.uri));
    let reinterned = sample(&registry, all_strings);
    assert_eq!([live, partial, retired, reinterned], [0, 1, 1, 1]);
}

/// Different URIs need independent probes, even when the first still has a live owner.
#[test]
fn frozen_links_uri_fallback_distinguishes_two_shared_targets() {
    let mut registry = HyperlinkRegistry::new();
    let held = ["https://kept", "https://retired.invalid/second"].map(|uri| {
        let hid = registry.intern_or_reject(Some("same"), uri).unwrap();
        let link = registry.lookup(hid).unwrap().clone();
        assert_eq!(registry.displaced_string_bytes(hid, &link, |_| panic!("live scratch")), 0);
        (hid, link)
    });
    let survivor = registry.intern_or_reject(None, "https://kept").unwrap();
    assert_eq!(registry.retain_live(&HashSet::from([survivor])), 2);
    let mut seen = HashSet::new();
    URI_FALLBACKS.set(0);
    let mut bytes = 0;
    for (hid, link) in held.iter().chain(&held) {
        bytes +=
            registry.displaced_string_bytes(*hid, link, |text| seen.insert(text.as_ptr().addr()));
    }
    assert_eq!(URI_FALLBACKS.replace(0), 2);
    assert_eq!(bytes, 2 * arc_bytes("same") + arc_bytes("https://retired.invalid/second"));
}
