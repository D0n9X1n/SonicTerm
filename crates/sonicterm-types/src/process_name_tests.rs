use super::normalize_proc_name;

/// The shared key keeps OS path rules identical, removes only one wrapper, and never parses argv.
#[test]
fn process_name_normalization_preserves_exact_matching_vectors() {
    for (raw, expected) in [
        ("/usr/local/bin/Claude", "claude"),
        (r"C:\Program Files\Claude\Claude.EXE", "claude"),
        ("/bin/-ZSH", "zsh"),
        ("--zsh", "-zsh"),
        ("PowerShell.EXE", "powershell"),
        ("tool.exe.exe", "tool.exe"),
        ("NVIM", "nvim"),
        ("python3.12", "python3.12"),
        ("archive.com", "archive.com"),
        ("/opt/tools.v2/bin/Node.EXE", "node"),
        (r"C:\tools.v2\bin\Node.EXE", "node"),
        (r"C:\bin\node.exe --version", "node.exe --version"),
        (r"C:\tools/mixed\-CUSTOM.EXE", "custom"),
        ("ÉDITOR.EXE", "Éditor"),
        (" tool ", " tool "),
        ("", ""),
        ("/usr/bin/", ""),
        (r"C:\bin\", ""),
        ("-", ""),
        ("-.EXE", ""),
    ] {
        assert_eq!(normalize_proc_name(raw), expected, "{raw:?}");
    }
}
