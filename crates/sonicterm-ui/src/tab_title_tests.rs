use super::*;

/// Direct-launch filenames normalize once for icon lookup while their displayed body stays verbatim.
#[test]
fn direct_launch_normalizes_filename_once_without_renormalizing_foreground() {
    assert_eq!(
        format_tab_title_launched(0, None, None, None, Some(r"C:\Tools\-NVIM.EXE")),
        "#1 \u{e6ae} C:\\Tools\\-NVIM.EXE"
    );
    assert_eq!(
        format_tab_title_launched(0, None, Some("-zsh"), None, Some("NVIM.EXE")),
        "#1 \u{f120} NVIM.EXE"
    );
}

/// The tab formatter uses the approved distinct AI, editor, multiplexer, and terminal fallback glyphs.
#[test]
fn approved_tab_icons_reach_formatted_titles() {
    for (process, glyph) in [
        ("claude", '\u{ec82}'),
        ("copilot", '\u{ec1e}'),
        ("nvim", '\u{e6ae}'),
        ("tmux", '\u{ebc8}'),
        ("unknown", '\u{f120}'),
    ] {
        assert_eq!(format_tab_title(0, None, Some(process), None), format!("#1 {glyph} shell"));
    }
}

struct ProcessFamily {
    category: &'static str,
    application: &'static str,
    aliases: &'static [&'static str],
    icon: char,
    glyph: &'static str,
}

const PROCESS_FAMILIES: &[ProcessFamily] = &[
    ProcessFamily {
        category: "AI",
        application: "Claude Code",
        aliases: &["claude", "claude-code"],
        icon: '\u{ec82}',
        glyph: "custom-claude",
    },
    ProcessFamily {
        category: "AI",
        application: "GitHub Copilot CLI",
        aliases: &["copilot", "github-copilot", "github-copilot-cli"],
        icon: '\u{ec1e}',
        glyph: "custom-copilot",
    },
    ProcessFamily {
        category: "Shell",
        application: "Zsh",
        aliases: &["zsh"],
        icon: '\u{e84f}',
        glyph: "dev-ohmyzsh",
    },
    ProcessFamily {
        category: "Shell",
        application: "Bash",
        aliases: &["bash"],
        icon: '\u{e760}',
        glyph: "dev-bash",
    },
    ProcessFamily {
        category: "Shell",
        application: "Fish",
        aliases: &["fish"],
        icon: '\u{ee41}',
        glyph: "fa-fish",
    },
    ProcessFamily {
        category: "Shell",
        application: "POSIX shell",
        aliases: &["sh", "dash"],
        icon: '\u{ea85}',
        glyph: "seti-shell",
    },
    ProcessFamily {
        category: "Shell",
        application: "PowerShell",
        aliases: &["pwsh", "powershell"],
        icon: '\u{ebc7}',
        glyph: "cod-terminal-powershell",
    },
    ProcessFamily {
        category: "Shell",
        application: "Command Prompt",
        aliases: &["cmd"],
        icon: '\u{ebc4}',
        glyph: "cod-terminal-cmd",
    },
    ProcessFamily {
        category: "Editor",
        application: "Vim / Neovim",
        aliases: &["vim", "vi", "nvi"],
        icon: '\u{e62b}',
        glyph: "custom-vim",
    },
    ProcessFamily {
        category: "Editor",
        application: "Visual Studio Code",
        aliases: &["code", "code-insiders", "codium", "vscodium"],
        icon: '\u{e8da}',
        glyph: "dev-vscode",
    },
    ProcessFamily {
        category: "Editor",
        application: "Emacs",
        aliases: &["emacs", "emacsclient"],
        icon: '\u{e7cf}',
        glyph: "dev-emacs",
    },
    ProcessFamily {
        category: "Editor",
        application: "Nano",
        aliases: &["nano"],
        icon: '\u{e838}',
        glyph: "dev-nano",
    },
    ProcessFamily {
        category: "Remote / mux",
        application: "SSH / Mosh",
        aliases: &["ssh", "mosh"],
        icon: '\u{f08c0}',
        glyph: "md-ssh",
    },
    ProcessFamily {
        category: "Remote / mux",
        application: "rmux / tmux / herdr",
        aliases: &["rmux", "herdr"],
        icon: '\u{f0574}',
        glyph: "md-view-quilt",
    },
    ProcessFamily {
        category: "Remote / mux",
        application: "GNU Screen",
        aliases: &["screen"],
        icon: '\u{eb4c}',
        glyph: "cod-screen-full",
    },
    ProcessFamily {
        category: "Source control",
        application: "Git",
        aliases: &["git", "lazygit", "tig"],
        icon: '\u{f1d3}',
        glyph: "fa-git",
    },
    ProcessFamily {
        category: "Source control",
        application: "GitHub CLI",
        aliases: &["gh", "hub"],
        icon: '\u{f470}',
        glyph: "oct-logo-github",
    },
    ProcessFamily {
        category: "Source control",
        application: "GitLab CLI",
        aliases: &["glab"],
        icon: '\u{e7eb}',
        glyph: "dev-gitlab",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Rust",
        aliases: &["cargo", "rustc", "rust-analyzer"],
        icon: '\u{f1617}',
        glyph: "md-language-rust",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Python",
        aliases: &["python", "python3", "ipython", "pip", "pip3"],
        icon: '\u{f0320}',
        glyph: "md-language-python",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Go",
        aliases: &["go", "gofmt", "gopls"],
        icon: '\u{e724}',
        glyph: "dev-go",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Java",
        aliases: &["java", "javac"],
        icon: '\u{e738}',
        glyph: "dev-java",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Maven",
        aliases: &["mvn", "mvnw"],
        icon: '\u{e82c}',
        glyph: "dev-maven",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Gradle",
        aliases: &["gradle", "gradlew"],
        icon: '\u{e7f2}',
        glyph: "dev-gradle",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Ruby",
        aliases: &["ruby", "irb", "bundle", "bundler", "gem", "rails"],
        icon: '\u{e739}',
        glyph: "dev-ruby",
    },
    ProcessFamily {
        category: "Language / build",
        application: "PHP",
        aliases: &["php", "php-fpm"],
        icon: '\u{e73d}',
        glyph: "dev-php",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Composer",
        aliases: &["composer"],
        icon: '\u{e783}',
        glyph: "dev-composer",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Lua",
        aliases: &["lua", "luajit"],
        icon: '\u{e826}',
        glyph: "dev-lua",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Swift",
        aliases: &["swift", "swiftc"],
        icon: '\u{e755}',
        glyph: "dev-swift",
    },
    ProcessFamily {
        category: "Language / build",
        application: "Zig",
        aliases: &["zig"],
        icon: '\u{e8ef}',
        glyph: "dev-zig",
    },
    ProcessFamily {
        category: "Language / build",
        application: ".NET",
        aliases: &["dotnet"],
        icon: '\u{e77f}',
        glyph: "dev-dotnet",
    },
    ProcessFamily {
        category: "Package / runtime",
        application: "Node.js",
        aliases: &["node", "nodejs"],
        icon: '\u{e719}',
        glyph: "dev-nodejs",
    },
    ProcessFamily {
        category: "Package / runtime",
        application: "npm",
        aliases: &["npm", "npx"],
        icon: '\u{e71e}',
        glyph: "dev-npm",
    },
    ProcessFamily {
        category: "Package / runtime",
        application: "pnpm",
        aliases: &["pnpm"],
        icon: '\u{e865}',
        glyph: "dev-pnpm",
    },
    ProcessFamily {
        category: "Package / runtime",
        application: "Yarn",
        aliases: &["yarn", "yarnpkg"],
        icon: '\u{e8ec}',
        glyph: "dev-yarn",
    },
    ProcessFamily {
        category: "Package / runtime",
        application: "Deno",
        aliases: &["deno"],
        icon: '\u{e7c0}',
        glyph: "dev-denojs",
    },
    ProcessFamily {
        category: "Package / runtime",
        application: "Bun",
        aliases: &["bun"],
        icon: '\u{e76f}',
        glyph: "dev-bun",
    },
    ProcessFamily {
        category: "Container / build",
        application: "Docker",
        aliases: &["docker", "docker-compose"],
        icon: '\u{e7b0}',
        glyph: "dev-docker",
    },
    ProcessFamily {
        category: "Container / build",
        application: "Podman",
        aliases: &["podman"],
        icon: '\u{e866}',
        glyph: "dev-podman",
    },
    ProcessFamily {
        category: "Container / build",
        application: "Make",
        aliases: &["make", "gmake"],
        icon: '\u{f1323}',
        glyph: "md-hammer-wrench",
    },
    ProcessFamily {
        category: "Container / build",
        application: "CMake",
        aliases: &["cmake"],
        icon: '\u{e794}',
        glyph: "dev-cmake",
    },
    ProcessFamily {
        category: "Container / build",
        application: "Ninja",
        aliases: &["ninja"],
        icon: '\u{f0774}',
        glyph: "md-ninja",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Kubernetes",
        aliases: &["kubectl", "k9s", "minikube"],
        icon: '\u{e81d}',
        glyph: "dev-kubernetes",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Helm",
        aliases: &["helm"],
        icon: '\u{e7fb}',
        glyph: "dev-helm",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Terraform / OpenTofu",
        aliases: &["terraform", "tofu", "opentofu"],
        icon: '\u{e8bd}',
        glyph: "dev-terraform",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Ansible",
        aliases: &["ansible", "ansible-playbook"],
        icon: '\u{e723}',
        glyph: "dev-ansible",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Pulumi",
        aliases: &["pulumi"],
        icon: '\u{e873}',
        glyph: "dev-pulumi",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "AWS CLI",
        aliases: &["aws"],
        icon: '\u{e7ad}',
        glyph: "dev-aws",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Azure CLI",
        aliases: &["az", "azure"],
        icon: '\u{e754}',
        glyph: "dev-azure",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Google Cloud CLI",
        aliases: &["gcloud"],
        icon: '\u{e7f1}',
        glyph: "dev-googlecloud",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Cloudflare",
        aliases: &["cloudflared", "wrangler"],
        icon: '\u{e792}',
        glyph: "dev-cloudflare",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Vercel",
        aliases: &["vercel"],
        icon: '\u{e8d3}',
        glyph: "dev-vercel",
    },
    ProcessFamily {
        category: "DevOps / cloud",
        application: "Netlify",
        aliases: &["netlify"],
        icon: '\u{e83c}',
        glyph: "dev-netlify",
    },
    ProcessFamily {
        category: "Database",
        application: "PostgreSQL",
        aliases: &["psql", "postgres", "postmaster"],
        icon: '\u{e76e}',
        glyph: "dev-postgresql",
    },
    ProcessFamily {
        category: "Database",
        application: "MySQL",
        aliases: &["mysql", "mysqld"],
        icon: '\u{e704}',
        glyph: "dev-mysql",
    },
    ProcessFamily {
        category: "Database",
        application: "MariaDB",
        aliases: &["mariadb", "mariadbd"],
        icon: '\u{e828}',
        glyph: "dev-mariadb",
    },
    ProcessFamily {
        category: "Database",
        application: "Redis",
        aliases: &["redis-cli", "redis-server", "redis-sentinel"],
        icon: '\u{e76d}',
        glyph: "dev-redis",
    },
    ProcessFamily {
        category: "Database",
        application: "SQLite",
        aliases: &["sqlite", "sqlite3"],
        icon: '\u{e7c4}',
        glyph: "dev-sqlite",
    },
    ProcessFamily {
        category: "Database",
        application: "MongoDB",
        aliases: &["mongo", "mongod", "mongosh"],
        icon: '\u{e7a4}',
        glyph: "dev-mongodb",
    },
];

fn mixed_case(alias: &str) -> String {
    alias
        .chars()
        .enumerate()
        .map(
            |(index, character)| {
                if index % 2 == 0 {
                    character.to_ascii_uppercase()
                } else {
                    character
                }
            },
        )
        .collect()
}

#[test]
fn display_labels_prefix_only_tabs_after_the_first() {
    assert_eq!(tab_display_label(0, "first"), "first");
    assert_eq!(tab_display_label(1, "second"), "│ second");
    assert_eq!(tab_display_label(12, "later"), "│ later");
}

#[test]
fn cwd_takes_precedence_and_is_reduced_to_two_components() {
    let title =
        format_tab_title(2, Some("/Users/alice/project/"), Some("NVIM"), Some("ignored raw title"));

    assert_eq!(title, "#3 \u{e6ae} alice/project");
}

// Multiplexer titles identify the selected session/window even when its shell reports a CWD.
#[test]
fn multiplexer_titles_take_precedence_over_cwd() {
    for process in ["rmux", "RMUX", "tmux", "screen", "herdr"] {
        let title = format_tab_title(
            0,
            Some("/work/project"),
            Some(process),
            Some("  session · build;logs  "),
        );
        assert!(title.ends_with("session · build;logs"));
        assert!(format_tab_title(0, Some("/work/project"), Some(process), Some(" "))
            .ends_with("work/project"));
    }
    for process in ["zsh", "rmux-helper", "/bin/rmux", "herdr-core"] {
        assert!(format_tab_title(0, Some("/work/project"), Some(process), Some("session"))
            .ends_with("work/project"));
    }
}

/// The generated label keeps the root marker or the last two nonempty components, with
/// exactly one separator between them. Isolate the default folder glyph from policy reloads.
#[test]
fn cwd_reduction_handles_root_single_and_repeated_separators() {
    use crate::tab_icons::{set_tab_icon_policy, with_scoped_tab_icons, TabIconPolicy};
    with_scoped_tab_icons(|| {
        set_tab_icon_policy(TabIconPolicy::default());
        for (cwd, expected) in [
            ("/", "/"),
            ("////", "/"),
            ("/tmp/", "tmp"),
            ("//srv///repo//src///", "repo/src"),
            ("relative/path", "relative/path"),
        ] {
            assert_eq!(
                format_tab_title(0, Some(cwd), None, None),
                format!("#1 \u{f07b} {expected}")
            );
        }
    });
}

#[test]
fn raw_titles_are_trimmed_and_blank_titles_fall_back_to_shell() {
    assert_eq!(format_tab_title(0, None, None, Some("  build log  ")), "#1 \u{f120} build log");
    assert_eq!(format_tab_title(0, None, None, Some(" \t\n ")), "#1 \u{f120} shell");
    assert_eq!(format_tab_title(0, None, None, None), "#1 \u{f120} shell");
}

#[test]
fn unknown_processes_use_context_sensitive_fallback_icons() {
    assert_eq!(
        format_tab_title(0, Some("/work/tree"), Some("tool"), None),
        "#1 \u{f07b} work/tree"
    );
    assert_eq!(format_tab_title(0, None, Some("tool"), Some("remote")), "#1 \u{f120} remote");
}

#[test]
fn every_approved_alias_maps_case_insensitively_to_its_bundled_glyph() {
    for family in PROCESS_FAMILIES {
        for alias in family.aliases {
            for process in [(*alias).to_string(), mixed_case(alias)] {
                assert_eq!(
                    icon_for_process(Some(&process), false),
                    family.icon,
                    "{}/{} alias {process} should use {}",
                    family.category,
                    family.application,
                    family.glyph
                );
            }
        }
    }
}

#[test]
fn claude_and_copilot_are_distinct_non_generic_icons() {
    let claude = icon_for_process(Some("claude"), false);
    let copilot = icon_for_process(Some("copilot"), false);

    assert_eq!(claude, '\u{ec82}');
    assert_eq!(copilot, '\u{ec1e}');
    assert_ne!(claude, copilot);
    assert!(!['\u{f07b}', '\u{f120}'].contains(&claude));
    assert!(!['\u{f07b}', '\u{f120}'].contains(&copilot));
}

#[test]
fn corrected_families_do_not_use_stale_bundled_glyphs() {
    for alias in ["node", "npm", "npx", "pnpm", "yarn", "deno", "bun"] {
        assert_ne!(icon_for_process(Some(alias), false), '\u{f1842}', "alias {alias}");
    }
    for alias in ["docker", "docker-compose", "podman"] {
        assert_ne!(icon_for_process(Some(alias), false), '\u{f0867}', "alias {alias}");
    }
    for alias in ["make", "gmake", "cmake", "ninja"] {
        assert_ne!(icon_for_process(Some(alias), false), '\u{f05b4}', "alias {alias}");
    }
}

#[test]
fn process_matching_is_exact_and_does_not_parse_paths_arguments_or_titles() {
    assert_eq!(icon_for_process(Some("/usr/bin/node"), false), '\u{f120}');
    assert_eq!(icon_for_process(Some("node --version"), false), '\u{f120}');
    assert_eq!(icon_for_process(Some("node.exe"), false), '\u{f120}');
    assert_eq!(format_tab_title(0, None, Some("unknown"), Some("node")), "#1 \u{f120} node");
}

/// The public working set equals the typed builtin table and contains no duplicate glyphs.
#[test]
fn program_icons_list_every_builtin_glyph_once() {
    let mapped: std::collections::BTreeSet<char> =
        crate::tab_icons::BUILTIN_ICONS.iter().map(|family| family.glyph).collect();
    let listed: std::collections::BTreeSet<char> = PROGRAM_ICONS.iter().copied().collect();
    assert_eq!(listed.len(), PROGRAM_ICONS.len());
    assert_eq!(mapped, listed);
}

/// A direct launch's program names the body only when there is no OSC title, no folder and no
/// multiplexer title, in place of `shell`; it names the icon until a foreground process is known.
#[test]
fn a_launched_program_is_the_last_fallback_before_shell() {
    let launched = Some("sleep");
    assert_eq!(format_tab_title_launched(0, None, None, None, launched), "#1 \u{F120} sleep");
    assert_eq!(format_tab_title_launched(0, None, None, None, None), "#1 \u{F120} shell");
    assert!(format_tab_title_launched(0, Some("/w/project"), None, None, launched)
        .ends_with(" w/project"));
    assert!(format_tab_title_launched(0, None, None, Some("own title"), launched)
        .ends_with(" own title"));
    // A blank name names nothing; a blank OSC title leaves the program's name in place.
    assert!(format_tab_title_launched(0, None, None, None, Some("  ")).ends_with(" shell"));
    assert!(format_tab_title_launched(0, None, None, Some(" "), launched).ends_with(" sleep"));
    // The launched name gives the icon only until the foreground process is known.
    assert_eq!(format_tab_title_launched(0, None, None, None, Some("nvim")), "#1 \u{E6AE} nvim");
    assert_eq!(
        format_tab_title_launched(0, None, Some("zsh"), None, Some("nvim")),
        "#1 \u{E84F} nvim"
    );
    // A program named like a multiplexer is not taken for one: its name is not a session title.
    assert!(format_tab_title_launched(0, Some("/w/p"), None, None, Some("tmux")).ends_with(" w/p"));
}

/// `format_tab_title` is the launched form with no program, so existing callers and the perf
/// harness, which builds against older trees, read exactly what they read before.
#[test]
fn format_tab_title_is_the_launched_form_without_a_program() {
    for (cwd, process, raw) in [
        (None, None, None),
        (Some("/a/b"), Some("zsh"), None),
        (None, Some("tmux"), Some("session")),
        (None, None, Some("title")),
    ] {
        assert_eq!(
            format_tab_title(4, cwd, process, raw),
            format_tab_title_launched(4, cwd, process, raw, None)
        );
    }
}
