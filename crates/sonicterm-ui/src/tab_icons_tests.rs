//! Executable icon policy contracts, independent of rendering and native processes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::*;

const APPROVED: &[(&str, &[&str], char)] = &[
    ("default", &[], '\u{f120}'),
    ("folder", &[], '\u{f07b}'),
    ("claude", &["claude", "claude-code"], '\u{ec82}'),
    ("codex", &["codex"], '\u{ec81}'),
    ("copilot", &["copilot", "github-copilot", "github-copilot-cli"], '\u{ec1e}'),
    ("gemini", &["gemini"], '\u{f0ae2}'),
    ("cursor", &["cursor-agent", "cursor"], '\u{ec5c}'),
    ("devin", &["devin"], '\u{ec20}'),
    ("agy", &["agy"], '\u{f0018}'),
    ("cline", &["cline"], '\u{f07b7}'),
    ("omp", &["omp"], '\u{ebd2}'),
    ("mastracode", &["mastracode"], '\u{f0628}'),
    ("opencode", &["opencode"], '\u{f1cb}'),
    ("pi", &["pi"], '\u{f03ff}'),
    ("kimi", &["kimi"], '\u{f0b12}'),
    ("kiro", &["kiro", "kiro-cli"], '\u{ebcf}'),
    ("droid", &["droid"], '\u{f0032}'),
    ("amp", &["amp"], '\u{f0241}'),
    ("grok", &["grok"], '\u{ea61}'),
    ("hermes", &["hermes"], '\u{f06d3}'),
    ("kilo", &["kilo", "kilocode"], '\u{f029a}'),
    ("qodercli", &["qodercli"], '\u{f0432}'),
    ("qwen", &["qwen"], '\u{f1b3}'),
    ("letta", &["letta"], '\u{f01a7}'),
    ("maki", &["maki"], '\u{ebd5}'),
    ("muse", &["muse"], '\u{ec1b}'),
    ("zsh", &["zsh"], '\u{e84f}'),
    ("bash", &["bash"], '\u{e760}'),
    ("fish", &["fish"], '\u{ee41}'),
    ("sh", &["sh", "dash"], '\u{ea85}'),
    ("pwsh", &["pwsh", "powershell"], '\u{ebc7}'),
    ("cmd", &["cmd"], '\u{ebc4}'),
    ("vim", &["vim", "vi", "nvi"], '\u{e62b}'),
    ("neovim", &["nvim"], '\u{e6ae}'),
    ("vscode", &["code", "code-insiders", "codium", "vscodium"], '\u{e8da}'),
    ("emacs", &["emacs", "emacsclient"], '\u{e7cf}'),
    ("nano", &["nano"], '\u{e838}'),
    ("ssh", &["ssh", "mosh"], '\u{f08c0}'),
    ("tmux", &["tmux"], '\u{ebc8}'),
    ("rmux", &["rmux", "herdr"], '\u{f0574}'),
    ("screen", &["screen"], '\u{eb4c}'),
    ("git", &["git", "lazygit", "tig"], '\u{f1d3}'),
    ("github", &["gh", "hub"], '\u{f470}'),
    ("gitlab", &["glab"], '\u{e7eb}'),
    ("rust", &["cargo", "rustc", "rust-analyzer"], '\u{f1617}'),
    ("python", &["python", "python3", "ipython", "pip", "pip3"], '\u{f0320}'),
    ("go", &["go", "gofmt", "gopls"], '\u{e724}'),
    ("java", &["java", "javac"], '\u{e738}'),
    ("maven", &["mvn", "mvnw"], '\u{e82c}'),
    ("gradle", &["gradle", "gradlew"], '\u{e7f2}'),
    ("ruby", &["ruby", "irb", "bundle", "bundler", "gem", "rails"], '\u{e739}'),
    ("php", &["php", "php-fpm"], '\u{e73d}'),
    ("composer", &["composer"], '\u{e783}'),
    ("lua", &["lua", "luajit"], '\u{e826}'),
    ("swift", &["swift", "swiftc"], '\u{e755}'),
    ("zig", &["zig"], '\u{e8ef}'),
    ("dotnet", &["dotnet"], '\u{e77f}'),
    ("node", &["node", "nodejs"], '\u{e719}'),
    ("npm", &["npm", "npx"], '\u{e71e}'),
    ("pnpm", &["pnpm"], '\u{e865}'),
    ("yarn", &["yarn", "yarnpkg"], '\u{e8ec}'),
    ("deno", &["deno"], '\u{e7c0}'),
    ("bun", &["bun"], '\u{e76f}'),
    ("make", &["make", "gmake"], '\u{f1323}'),
    ("cmake", &["cmake"], '\u{e794}'),
    ("ninja", &["ninja"], '\u{f0774}'),
    ("docker", &["docker", "docker-compose"], '\u{e7b0}'),
    ("podman", &["podman"], '\u{e866}'),
    ("kubernetes", &["kubectl", "k9s", "minikube"], '\u{e81d}'),
    ("helm", &["helm"], '\u{e7fb}'),
    ("terraform", &["terraform", "tofu", "opentofu"], '\u{e8bd}'),
    ("ansible", &["ansible", "ansible-playbook"], '\u{e723}'),
    ("pulumi", &["pulumi"], '\u{e873}'),
    ("aws", &["aws"], '\u{e7ad}'),
    ("azure", &["az", "azure"], '\u{e754}'),
    ("gcloud", &["gcloud"], '\u{e7f1}'),
    ("cloudflare", &["cloudflared", "wrangler"], '\u{e792}'),
    ("vercel", &["vercel"], '\u{e8d3}'),
    ("netlify", &["netlify"], '\u{e83c}'),
    ("postgres", &["psql", "postgres", "postmaster"], '\u{e76e}'),
    ("mysql", &["mysql", "mysqld"], '\u{e704}'),
    ("mariadb", &["mariadb", "mariadbd"], '\u{e828}'),
    ("redis", &["redis-cli", "redis-server", "redis-sentinel"], '\u{e76d}'),
    ("sqlite", &["sqlite", "sqlite3"], '\u{e7c4}'),
    ("mongodb", &["mongo", "mongod", "mongosh"], '\u{e7a4}'),
    ("monitor", &["top", "htop", "btop"], '\u{f0127}'),
    ("pager", &["less", "more", "man"], '\u{f00bd}'),
    ("homebrew", &["brew"], '\u{e7fd}'),
    ("nix", &["nix", "nix-shell"], '\u{f1105}'),
];

/// Every approved alias has its exact glyph; already-normalized foreground names only fold ASCII case.
#[test]
fn every_approved_family_and_alias_uses_its_exact_builtin_glyph() {
    assert_eq!(APPROVED.len(), 89);
    let policy = TabIconPolicy::default();
    for &(key, aliases, glyph) in APPROVED {
        if matches!(key, "default" | "folder") {
            continue;
        }
        for name in aliases {
            for executable in [name.to_string(), name.to_ascii_uppercase()] {
                assert_eq!(
                    policy.icon_for_process(Some(&executable), false),
                    glyph,
                    "{executable}"
                );
            }
        }
    }
}

/// A normalized foreground identity is not normalized twice: one remaining login dash or exe suffix is significant.
#[test]
fn normalized_foreground_keys_keep_remaining_dash_and_exe_suffix() {
    let policy = TabIconPolicy::new(BTreeMap::from([
        ("-zsh".into(), '\u{e001}'),
        ("tool.exe".into(), '\u{e002}'),
        ("tool".into(), '\u{e003}'),
    ]));
    assert_eq!(policy.icon_for_process(Some("-zsh"), false), '\u{e001}');
    assert_eq!(policy.icon_for_process(Some("tool.exe"), false), '\u{e002}');
    assert_eq!(policy.icon_for_process(Some("/bin/zsh"), false), '\u{f120}');
    assert_eq!(policy.icon_for_process(Some("zsh.exe"), false), '\u{f120}');
}

/// Family configuration keys are not extra executable aliases; unknown names keep contextual fallbacks.
#[test]
fn family_keys_do_not_invent_executable_aliases() {
    let policy = TabIconPolicy::default();
    for name in ["default", "folder", "pager", "monitor", "rust", "neovim"] {
        assert_eq!(policy.icon_for_process(Some(name), true), '\u{f07b}', "{name}");
        assert_eq!(policy.icon_for_process(Some(name), false), '\u{f120}', "{name}");
    }
}

/// Overrides resolve exact executable before family key, then builtin and the configured folder/default fallbacks.
#[test]
fn overrides_follow_exact_family_builtin_and_context_precedence() {
    let policy = TabIconPolicy::new(BTreeMap::from([
        ("nvim".to_owned(), '\u{e001}'),
        ("neovim".to_owned(), '\u{e002}'),
        ("rust".to_owned(), '\u{e003}'),
        ("rustc".to_owned(), '\u{e004}'),
        ("custom-tool".to_owned(), '\u{e005}'),
        ("folder".to_owned(), '\u{e006}'),
        ("default".to_owned(), '\u{e007}'),
    ]));
    for (name, glyph) in [
        ("nvim", '\u{e001}'),
        // ASCII case folding must find the exact executable override before the distinct family glyph.
        ("NvIm", '\u{e001}'),
        ("neovim", '\u{e002}'),
        ("cargo", '\u{e003}'),
        ("rust-analyzer", '\u{e003}'),
        ("rustc", '\u{e004}'),
        ("custom-tool", '\u{e005}'),
        ("vim", '\u{e62b}'),
    ] {
        assert_eq!(policy.icon_for_process(Some(name), true), glyph, "{name}");
    }
    assert_eq!(policy.icon_for_process(Some("nvim --version"), false), '\u{e007}');
    assert_eq!(policy.icon_for_process(Some("unknown"), true), '\u{e006}');
    assert_eq!(policy.icon_for_process(None, false), '\u{e007}');
    assert_eq!(TabIconPolicy::default().icon_for_process(None, true), '\u{f07b}');
    assert_eq!(TabIconPolicy::default().icon_for_process(None, false), '\u{f120}');
}

/// The public working-set catalogue is deduplicated builtins only, never runtime overrides.
#[test]
fn program_icons_are_exactly_the_typed_builtin_glyph_set() {
    let expected: BTreeSet<_> = APPROVED.iter().map(|entry| entry.2).collect();
    let listed: BTreeSet<_> = crate::tab_title::PROGRAM_ICONS.iter().copied().collect();
    assert_eq!(listed, expected);
    assert_eq!(listed.len(), crate::tab_title::PROGRAM_ICONS.len());
    with_scoped_tab_icons(|| {
        set_tab_icon_policy(TabIconPolicy::new(BTreeMap::from([("claude".into(), '\u{e001}')])));
        assert_eq!(
            crate::tab_title::PROGRAM_ICONS.iter().copied().collect::<BTreeSet<_>>(),
            expected
        );
        assert!(tab_icon_policy().contains_glyph('\u{e001}'));
        assert!(tab_icon_policy().contains_glyph('\u{ec82}'));
    });
}

/// Nested scopes restore the outer immutable snapshot on normal return and panic; setters never escape the scope.
#[test]
fn scoped_policy_restores_nested_and_panicking_setters() {
    let global = tab_icon_policy();
    with_scoped_tab_icons(|| {
        set_tab_icon_policy(TabIconPolicy::new(BTreeMap::from([("claude".into(), '\u{e001}')])));
        let outer = tab_icon_policy();
        with_scoped_tab_icons(|| {
            assert!(Arc::ptr_eq(&tab_icon_policy(), &outer));
            set_tab_icon_policy(TabIconPolicy::default());
            assert_eq!(tab_icon_policy().icon_for_process(Some("claude"), false), '\u{ec82}');
        });
        assert!(Arc::ptr_eq(&tab_icon_policy(), &outer));
        let panicked = std::panic::catch_unwind(|| {
            with_scoped_tab_icons(|| {
                set_tab_icon_policy(TabIconPolicy::default());
                panic!("scope unwind");
            })
        });
        assert!(panicked.is_err());
        assert!(Arc::ptr_eq(&tab_icon_policy(), &outer));
        assert_eq!(outer.icon_for_process(Some("claude"), false), '\u{e001}');
    });
    assert!(Arc::ptr_eq(&tab_icon_policy(), &global));
}

/// Concurrent formatter readers observe only their scoped setters, not another test thread's policy.
#[test]
fn parallel_scopes_isolate_getters_setters_and_formatter_snapshots() {
    let barrier = Arc::new(std::sync::Barrier::new(2));
    std::thread::scope(|scope| {
        for glyph in ['\u{e001}', '\u{e002}'] {
            let barrier = Arc::clone(&barrier);
            scope.spawn(move || {
                with_scoped_tab_icons(|| {
                    set_tab_icon_policy(TabIconPolicy::new(BTreeMap::from([(
                        "claude".into(),
                        glyph,
                    )])));
                    barrier.wait();
                    assert_eq!(
                        crate::tab_title::format_tab_title(0, None, Some("claude"), None),
                        format!("#1 {glyph} shell")
                    );
                })
            });
        }
    });
}
