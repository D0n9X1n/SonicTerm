use super::*;

/// Every accepted shell with its session options waits for the user; a command, a script, another
/// program or an option nobody recognizes does not.
#[test]
fn only_a_known_shell_without_a_command_waits_for_the_user() {
    let cases: [(&str, &str, bool); 41] = [
        ("/bin/zsh", "", true),
        ("/bin/zsh", "-l", true),
        ("bash", "--login -i", true),
        ("bash", "--norc --rcfile /tmp/rc -o vi", true),
        ("bash", "-c ls", false),
        ("bash", "-lc ls", false),
        ("bash", "-i -c ls", false),
        ("bash", "-o vi -c ls", false),
        ("sh", "build.sh", false),
        ("sh", "-- build.sh", false),
        ("fish", "-C ls", true),
        ("fish", "--command=ls", false),
        ("zsh", "-C build.sh", false),
        ("/opt/bin/nu", "", true),
        ("nu", "-c ls", false),
        (r"C:\Program Files\PowerShell\7\pwsh.exe", "", true),
        ("pwsh", "-NoLogo -NoProfile", true),
        ("pwsh", "-ExecutionPolicy Bypass", true),
        ("pwsh", "-NoExit -Command ls", true),
        ("pwsh", "-NoLogo -Command ls", false),
        ("pwsh", "-Command ls -NoExit", false),
        ("powershell.exe", "-File build.ps1", false),
        ("pwsh", "build.ps1", false),
        ("pwsh", "-EncodedCommand abc", false),
        ("cmd.exe", "", true),
        ("cmd.exe", "/Q", true),
        ("cmd.exe", "/K setup.bat /c", true),
        ("cmd.exe", "/c dir", false),
        ("cmd.exe", "/d/C dir", false),
        ("cmd.exe", "/R dir", false),
        ("wsl.exe", "", true),
        ("wsl.exe", "-d Ubuntu --cd ~", true),
        ("wsl.exe", "~ -u root", true),
        ("wsl.exe", "-d Ubuntu htop", false),
        ("wsl.exe", "-e htop", false),
        ("wsl.exe", "-- htop", false),
        ("ssh", "host", false),
        ("ssh", "", false),
        ("tmux", "", false),
        ("/usr/bin/htop", "", false),
        ("", "", false),
    ];
    for (program, args, waits) in cases {
        let args: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
        assert_eq!(starts_interactive(program, &args), waits, "{program} {args:?}");
    }
}
