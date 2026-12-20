use super::*;
use crate::workload::{
    parse_program_json, program_json, role_script,
    workload_tests::{NONCE, SCRATCH},
};

/// Real VT parsing must leave the indexed echo untouched while the lower region keeps scrolling.
#[test]
fn pane_matrix_duplex_band_is_fixed_and_load_excludes_echo() {
    use sonicterm_vt::vt::{CaptureStagingPool, Parser};
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(24, 4), None, CaptureStagingPool::new());
    parser.advance(START);
    let mut bytes = Vec::new();
    write_block(&mut bytes, 1, Some((0, b'a'))).unwrap();
    parser.advance(&bytes);
    let stamp = parser.grid().row_content_seq_at_abs(0);
    assert!(echo_matches(parser.grid(), 0, 'a'));
    assert!(!echo_matches(parser.grid(), 36, 'a'));
    assert_eq!(load_bytes(parser.grid()), Some(BLOCK_BYTES));
    bytes.clear();
    write_block(&mut bytes, 2, None).unwrap();
    parser.advance(&bytes);
    assert_eq!(parser.grid().scrollback_len(), 0);
    assert_eq!(parser.grid().row_content_seq_at_abs(0), stamp);
    assert_eq!(load_bytes(parser.grid()), Some(BLOCK_BYTES * 2));
    assert_eq!(parser.grid().row(2)[0].ch, 'y');
    assert!(echo_matches(parser.grid(), 0, 'a'));
    bytes.clear();
    write_block(&mut bytes, 3, Some((36, b'a'))).unwrap();
    parser.advance(&bytes);
    assert!(echo_matches(parser.grid(), 36, 'a'));
    assert!(!echo_matches(parser.grid(), 0, 'a'));
    assert!(write_block(&mut bytes, 4, Some((37, b'x'))).is_err());
}

/// A matrix child must not rebuild a normal full S13 plan if its cell is lost or changed in transit.
#[test]
fn pane_matrix_rebuild_requires_the_exact_program_cell() {
    let plan = crate::scenarios::MatrixCell::parse("4:multiple").unwrap().plan();
    let mut document: serde_json::Value =
        serde_json::from_str(&program_json(&plan, NONCE)).unwrap();
    document.as_object_mut().unwrap().remove("pane_matrix");
    assert!(parse_program_json(&document.to_string()).and_then(|spec| spec.plan()).is_err());
    document["pane_matrix"] = "2:one".into();
    assert!(parse_program_json(&document.to_string()).and_then(|spec| spec.plan()).is_err());
}

/// Each platform launches the same writers. A corrupt matrix name cannot select a different load.
#[test]
fn pane_matrix_program_and_script_share_the_actual_writer_layout() {
    for cell in
        ["1:all", "2:quiet", "4:multiple", "8:one", "32:all", "1:control-S2", "1:control-S3"]
    {
        let original = crate::scenarios::MatrixCell::parse(cell).unwrap().plan();
        let text = program_json(&original, NONCE);
        let spec = parse_program_json(&text).unwrap();
        let rebuilt = spec.plan().unwrap();
        assert_eq!(rebuilt.matrix, original.matrix);
        assert_eq!(rebuilt.roles, original.roles);
        let script = role_script(&original, SCRATCH, NONCE);
        assert_eq!(
            script.matches("workload/matrix-duplex").count(),
            usize::from(cell.ends_with(":all"))
        );
        if cell.ends_with(":all") {
            assert!(script.contains("stty raw -echo"));
            assert_eq!(script.matches("exec yes").count(), original.roles.len() - 1);
        }
        let malformed = text.replace(cell, "2:multiple");
        assert!(parse_program_json(&malformed).and_then(|spec| spec.plan()).is_err());
    }
}
