use super::*;

/// A path, any case and `.exe` all name the same multiplexer; a longer name names none.
#[test]
fn program_name_reads_the_last_path_component() {
    assert_eq!(program_name(TMUX), Some(TMUX));
    assert_eq!(program_name(&format!("/usr/bin/{TMUX}")), Some(TMUX));
    assert_eq!(program_name(&format!("C:\\tools\\{}.EXE", RMUX.to_uppercase())), Some(RMUX));
    for other in
        ["", "sh", &format!("{TMUX}inator"), &format!("{RMUX}-helper"), &format!("{TMUX}/")]
    {
        assert_eq!(program_name(other), None, "{other}");
    }
}
