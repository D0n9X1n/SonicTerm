use super::*;

/// The two kinds name two different lowercase programs.
#[test]
fn each_kind_has_its_own_lowercase_name() {
    let [tmux, rmux] = Multiplexer::ALL.map(Multiplexer::name);
    assert_ne!(tmux, rmux);
    for name in [tmux, rmux] {
        assert_eq!(name, name.to_ascii_lowercase());
    }
}

/// A process name in any case names its multiplexer; a path, `.exe` or a longer name names none.
#[test]
fn from_name_reads_an_exact_process_name() {
    for kind in Multiplexer::ALL {
        let name = kind.name();
        assert_eq!(Multiplexer::from_name(name), Some(kind));
        assert_eq!(Multiplexer::from_name(&name.to_uppercase()), Some(kind));
        for other in [
            format!("/usr/bin/{name}"),
            format!("{name}.exe"),
            format!("{name}inator"),
            format!("{name}-helper"),
            format!("{name}/"),
        ] {
            assert_eq!(Multiplexer::from_name(&other), None, "{other}");
        }
    }
    assert_eq!(Multiplexer::from_name(""), None);
    assert_eq!(Multiplexer::from_name("sh"), None);
}
