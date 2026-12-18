//! Executable tab-icon policy and immutable snapshots.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, RwLock};

/// One builtin icon family and the exact executable aliases it recognizes.
pub struct BuiltinIcon {
    /// Configuration family key used for overrides shared by its aliases.
    pub key: &'static str,
    /// Additional executable names, without descriptive fallback labels.
    pub aliases: &'static [&'static str],
    /// The bundled Nerd Font glyph.
    pub glyph: char,
}

/// Builtin families, including the default terminal and known-folder fallbacks.
pub const BUILTIN_ICONS: &[BuiltinIcon] = &[
    BuiltinIcon { key: "default", aliases: &[], glyph: '\u{f120}' },
    BuiltinIcon { key: "folder", aliases: &[], glyph: '\u{f07b}' },
    BuiltinIcon { key: "claude", aliases: &["claude", "claude-code"], glyph: '\u{ec82}' },
    BuiltinIcon { key: "codex", aliases: &["codex"], glyph: '\u{ec81}' },
    BuiltinIcon {
        key: "copilot",
        aliases: &["copilot", "github-copilot", "github-copilot-cli"],
        glyph: '\u{ec1e}',
    },
    BuiltinIcon { key: "gemini", aliases: &["gemini"], glyph: '\u{f0ae2}' },
    BuiltinIcon { key: "cursor", aliases: &["cursor-agent", "cursor"], glyph: '\u{ec5c}' },
    BuiltinIcon { key: "devin", aliases: &["devin"], glyph: '\u{ec20}' },
    BuiltinIcon { key: "agy", aliases: &["agy"], glyph: '\u{f0018}' },
    BuiltinIcon { key: "cline", aliases: &["cline"], glyph: '\u{f07b7}' },
    BuiltinIcon { key: "omp", aliases: &["omp"], glyph: '\u{ebd2}' },
    BuiltinIcon { key: "mastracode", aliases: &["mastracode"], glyph: '\u{f0628}' },
    BuiltinIcon { key: "opencode", aliases: &["opencode"], glyph: '\u{f1cb}' },
    BuiltinIcon { key: "pi", aliases: &["pi"], glyph: '\u{f03ff}' },
    BuiltinIcon { key: "kimi", aliases: &["kimi"], glyph: '\u{f0b12}' },
    BuiltinIcon { key: "kiro", aliases: &["kiro", "kiro-cli"], glyph: '\u{ebcf}' },
    BuiltinIcon { key: "droid", aliases: &["droid"], glyph: '\u{f0032}' },
    BuiltinIcon { key: "amp", aliases: &["amp"], glyph: '\u{f0241}' },
    BuiltinIcon { key: "grok", aliases: &["grok"], glyph: '\u{ea61}' },
    BuiltinIcon { key: "hermes", aliases: &["hermes"], glyph: '\u{f06d3}' },
    BuiltinIcon { key: "kilo", aliases: &["kilo", "kilocode"], glyph: '\u{f029a}' },
    BuiltinIcon { key: "qodercli", aliases: &["qodercli"], glyph: '\u{f0432}' },
    BuiltinIcon { key: "qwen", aliases: &["qwen"], glyph: '\u{f1b3}' },
    BuiltinIcon { key: "letta", aliases: &["letta"], glyph: '\u{f01a7}' },
    BuiltinIcon { key: "maki", aliases: &["maki"], glyph: '\u{ebd5}' },
    BuiltinIcon { key: "muse", aliases: &["muse"], glyph: '\u{ec1b}' },
    BuiltinIcon { key: "zsh", aliases: &["zsh"], glyph: '\u{e84f}' },
    BuiltinIcon { key: "bash", aliases: &["bash"], glyph: '\u{e760}' },
    BuiltinIcon { key: "fish", aliases: &["fish"], glyph: '\u{ee41}' },
    BuiltinIcon { key: "sh", aliases: &["sh", "dash"], glyph: '\u{ea85}' },
    BuiltinIcon { key: "pwsh", aliases: &["pwsh", "powershell"], glyph: '\u{ebc7}' },
    BuiltinIcon { key: "cmd", aliases: &["cmd"], glyph: '\u{ebc4}' },
    BuiltinIcon { key: "vim", aliases: &["vim", "vi", "nvi"], glyph: '\u{e62b}' },
    BuiltinIcon { key: "neovim", aliases: &["nvim"], glyph: '\u{e6ae}' },
    BuiltinIcon {
        key: "vscode",
        aliases: &["code", "code-insiders", "codium", "vscodium"],
        glyph: '\u{e8da}',
    },
    BuiltinIcon { key: "emacs", aliases: &["emacs", "emacsclient"], glyph: '\u{e7cf}' },
    BuiltinIcon { key: "nano", aliases: &["nano"], glyph: '\u{e838}' },
    BuiltinIcon { key: "ssh", aliases: &["ssh", "mosh"], glyph: '\u{f08c0}' },
    BuiltinIcon { key: "tmux", aliases: &["tmux"], glyph: '\u{ebc8}' },
    BuiltinIcon { key: "rmux", aliases: &["rmux", "herdr"], glyph: '\u{f0574}' },
    BuiltinIcon { key: "screen", aliases: &["screen"], glyph: '\u{eb4c}' },
    BuiltinIcon { key: "git", aliases: &["git", "lazygit", "tig"], glyph: '\u{f1d3}' },
    BuiltinIcon { key: "github", aliases: &["gh", "hub"], glyph: '\u{f470}' },
    BuiltinIcon { key: "gitlab", aliases: &["glab"], glyph: '\u{e7eb}' },
    BuiltinIcon { key: "rust", aliases: &["cargo", "rustc", "rust-analyzer"], glyph: '\u{f1617}' },
    BuiltinIcon {
        key: "python",
        aliases: &["python", "python3", "ipython", "pip", "pip3"],
        glyph: '\u{f0320}',
    },
    BuiltinIcon { key: "go", aliases: &["go", "gofmt", "gopls"], glyph: '\u{e724}' },
    BuiltinIcon { key: "java", aliases: &["java", "javac"], glyph: '\u{e738}' },
    BuiltinIcon { key: "maven", aliases: &["mvn", "mvnw"], glyph: '\u{e82c}' },
    BuiltinIcon { key: "gradle", aliases: &["gradle", "gradlew"], glyph: '\u{e7f2}' },
    BuiltinIcon {
        key: "ruby",
        aliases: &["ruby", "irb", "bundle", "bundler", "gem", "rails"],
        glyph: '\u{e739}',
    },
    BuiltinIcon { key: "php", aliases: &["php", "php-fpm"], glyph: '\u{e73d}' },
    BuiltinIcon { key: "composer", aliases: &["composer"], glyph: '\u{e783}' },
    BuiltinIcon { key: "lua", aliases: &["lua", "luajit"], glyph: '\u{e826}' },
    BuiltinIcon { key: "swift", aliases: &["swift", "swiftc"], glyph: '\u{e755}' },
    BuiltinIcon { key: "zig", aliases: &["zig"], glyph: '\u{e8ef}' },
    BuiltinIcon { key: "dotnet", aliases: &["dotnet"], glyph: '\u{e77f}' },
    BuiltinIcon { key: "node", aliases: &["node", "nodejs"], glyph: '\u{e719}' },
    BuiltinIcon { key: "npm", aliases: &["npm", "npx"], glyph: '\u{e71e}' },
    BuiltinIcon { key: "pnpm", aliases: &["pnpm"], glyph: '\u{e865}' },
    BuiltinIcon { key: "yarn", aliases: &["yarn", "yarnpkg"], glyph: '\u{e8ec}' },
    BuiltinIcon { key: "deno", aliases: &["deno"], glyph: '\u{e7c0}' },
    BuiltinIcon { key: "bun", aliases: &["bun"], glyph: '\u{e76f}' },
    BuiltinIcon { key: "make", aliases: &["make", "gmake"], glyph: '\u{f1323}' },
    BuiltinIcon { key: "cmake", aliases: &["cmake"], glyph: '\u{e794}' },
    BuiltinIcon { key: "ninja", aliases: &["ninja"], glyph: '\u{f0774}' },
    BuiltinIcon { key: "docker", aliases: &["docker", "docker-compose"], glyph: '\u{e7b0}' },
    BuiltinIcon { key: "podman", aliases: &["podman"], glyph: '\u{e866}' },
    BuiltinIcon { key: "kubernetes", aliases: &["kubectl", "k9s", "minikube"], glyph: '\u{e81d}' },
    BuiltinIcon { key: "helm", aliases: &["helm"], glyph: '\u{e7fb}' },
    BuiltinIcon {
        key: "terraform",
        aliases: &["terraform", "tofu", "opentofu"],
        glyph: '\u{e8bd}',
    },
    BuiltinIcon { key: "ansible", aliases: &["ansible", "ansible-playbook"], glyph: '\u{e723}' },
    BuiltinIcon { key: "pulumi", aliases: &["pulumi"], glyph: '\u{e873}' },
    BuiltinIcon { key: "aws", aliases: &["aws"], glyph: '\u{e7ad}' },
    BuiltinIcon { key: "azure", aliases: &["az", "azure"], glyph: '\u{e754}' },
    BuiltinIcon { key: "gcloud", aliases: &["gcloud"], glyph: '\u{e7f1}' },
    BuiltinIcon { key: "cloudflare", aliases: &["cloudflared", "wrangler"], glyph: '\u{e792}' },
    BuiltinIcon { key: "vercel", aliases: &["vercel"], glyph: '\u{e8d3}' },
    BuiltinIcon { key: "netlify", aliases: &["netlify"], glyph: '\u{e83c}' },
    BuiltinIcon {
        key: "postgres",
        aliases: &["psql", "postgres", "postmaster"],
        glyph: '\u{e76e}',
    },
    BuiltinIcon { key: "mysql", aliases: &["mysql", "mysqld"], glyph: '\u{e704}' },
    BuiltinIcon { key: "mariadb", aliases: &["mariadb", "mariadbd"], glyph: '\u{e828}' },
    BuiltinIcon {
        key: "redis",
        aliases: &["redis-cli", "redis-server", "redis-sentinel"],
        glyph: '\u{e76d}',
    },
    BuiltinIcon { key: "sqlite", aliases: &["sqlite", "sqlite3"], glyph: '\u{e7c4}' },
    BuiltinIcon { key: "mongodb", aliases: &["mongo", "mongod", "mongosh"], glyph: '\u{e7a4}' },
    BuiltinIcon { key: "monitor", aliases: &["top", "htop", "btop"], glyph: '\u{f0127}' },
    BuiltinIcon { key: "pager", aliases: &["less", "more", "man"], glyph: '\u{f00bd}' },
    BuiltinIcon { key: "homebrew", aliases: &["brew"], glyph: '\u{e7fd}' },
    BuiltinIcon { key: "nix", aliases: &["nix", "nix-shell"], glyph: '\u{f1105}' },
];

/// Deduplicated builtin glyph working set; user overrides never change the perf oracle.
pub const PROGRAM_ICONS: &[char] = &[
    '\u{e62b}',
    '\u{e6ae}',
    '\u{e704}',
    '\u{e719}',
    '\u{e71e}',
    '\u{e723}',
    '\u{e724}',
    '\u{e738}',
    '\u{e739}',
    '\u{e73d}',
    '\u{e754}',
    '\u{e755}',
    '\u{e760}',
    '\u{e76d}',
    '\u{e76e}',
    '\u{e76f}',
    '\u{e77f}',
    '\u{e783}',
    '\u{e792}',
    '\u{e794}',
    '\u{e7a4}',
    '\u{e7ad}',
    '\u{e7b0}',
    '\u{e7c0}',
    '\u{e7c4}',
    '\u{e7cf}',
    '\u{e7eb}',
    '\u{e7f1}',
    '\u{e7f2}',
    '\u{e7fb}',
    '\u{e7fd}',
    '\u{e81d}',
    '\u{e826}',
    '\u{e828}',
    '\u{e82c}',
    '\u{e838}',
    '\u{e83c}',
    '\u{e84f}',
    '\u{e865}',
    '\u{e866}',
    '\u{e873}',
    '\u{e8bd}',
    '\u{e8d3}',
    '\u{e8da}',
    '\u{e8ec}',
    '\u{e8ef}',
    '\u{ea61}',
    '\u{ea85}',
    '\u{eb4c}',
    '\u{ebc4}',
    '\u{ebc7}',
    '\u{ebc8}',
    '\u{ebcf}',
    '\u{ebd2}',
    '\u{ebd5}',
    '\u{ec1b}',
    '\u{ec1e}',
    '\u{ec20}',
    '\u{ec5c}',
    '\u{ec81}',
    '\u{ec82}',
    '\u{ee41}',
    '\u{f07b}',
    '\u{f120}',
    '\u{f1b3}',
    '\u{f1cb}',
    '\u{f1d3}',
    '\u{f470}',
    '\u{f0018}',
    '\u{f0032}',
    '\u{f00bd}',
    '\u{f0127}',
    '\u{f01a7}',
    '\u{f0241}',
    '\u{f029a}',
    '\u{f0320}',
    '\u{f03ff}',
    '\u{f0432}',
    '\u{f0574}',
    '\u{f0628}',
    '\u{f06d3}',
    '\u{f0774}',
    '\u{f07b7}',
    '\u{f08c0}',
    '\u{f0ae2}',
    '\u{f0b12}',
    '\u{f1105}',
    '\u{f1323}',
    '\u{f1617}',
];

/// Immutable per-executable overrides over the builtin family catalogue.
#[derive(Debug, Default)]
pub struct TabIconPolicy {
    overrides: BTreeMap<String, char>,
}

impl TabIconPolicy {
    /// Build a policy from the configuration resolver's validated normalized overrides.
    pub fn new(overrides: BTreeMap<String, char>) -> Self {
        Self { overrides }
    }

    /// Resolve exact executable, then family override, then builtin or contextual fallback.
    pub fn icon_for_process(&self, process: Option<&str>, has_cwd: bool) -> char {
        if let Some(name) = process {
            // When: process supplies a key, fold only ASCII case. Another login dash or .exe suffix is significant.
            let lowercase = name
                .bytes()
                .any(|byte| byte.is_ascii_uppercase())
                .then(|| name.to_ascii_lowercase());
            let name = lowercase.as_deref().unwrap_or(name);
            if let Some(&glyph) = self.overrides.get(name) {
                // When: overrides contains this exact name, its glyph wins over the family.
                return glyph;
            }
            if let Some(family) = BUILTIN_ICONS.iter().find(|family| family.aliases.contains(&name))
            {
                // When: name belongs to a builtin family, use its override before its shipped glyph.
                return self.overrides.get(family.key).copied().unwrap_or(family.glyph);
            }
        }
        let key = if has_cwd { "folder" } else { "default" };
        let fallback = if has_cwd {
            '\u{f07b}'
        } else {
            // When: has_cwd is false, unknown processes use the generic terminal glyph.
            '\u{f120}'
        };
        self.overrides.get(key).copied().unwrap_or(fallback)
    }

    /// Whether a glyph can occupy a generated title's icon slot under this policy.
    pub fn contains_glyph(&self, glyph: char) -> bool {
        PROGRAM_ICONS.contains(&glyph) || self.overrides.values().any(|&value| value == glyph)
    }
}

static POLICY: LazyLock<RwLock<Arc<TabIconPolicy>>> =
    LazyLock::new(|| RwLock::new(Arc::new(TabIconPolicy::default())));

thread_local! {
    static SCOPED_POLICY: RefCell<Option<Arc<TabIconPolicy>>> = const { RefCell::new(None) };
}

/// Snapshot the calling thread's scoped policy, or the process policy in production.
pub fn tab_icon_policy() -> Arc<TabIconPolicy> {
    SCOPED_POLICY.with(|slot| slot.borrow().clone()).unwrap_or_else(|| {
        Arc::clone(&POLICY.read().unwrap_or_else(|poisoned| poisoned.into_inner()))
    })
}

/// Replace the calling thread's policy in a scope, otherwise publish a new process snapshot.
// Lock order: slot's thread-local borrow ends before POLICY is write-locked; the two are never held together.
pub fn set_tab_icon_policy(policy: TabIconPolicy) {
    let policy = Arc::new(policy);
    let scoped = SCOPED_POLICY.with(|slot| {
        let mut current = slot.borrow_mut();
        if current.is_some() {
            *current = Some(Arc::clone(&policy));
            true
        } else {
            // When: current has no scope, the setter must publish to the process policy instead.
            false
        }
    });
    if !scoped {
        *POLICY.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = policy;
    }
}

struct RestorePolicy(Option<Arc<TabIconPolicy>>);

// Lifecycle: RestorePolicy restores SCOPED_POLICY on return and unwind, releasing the inner snapshot without changing global policy.
impl Drop for RestorePolicy {
    fn drop(&mut self) {
        SCOPED_POLICY.with(|slot| *slot.borrow_mut() = self.0.take());
    }
}

/// Run with private thread-local getters and setters, restoring any outer scope even after panic.
#[doc(hidden)]
pub fn with_scoped_tab_icons<T>(body: impl FnOnce() -> T) -> T {
    let initial = tab_icon_policy();
    let _restore = RestorePolicy(SCOPED_POLICY.with(|slot| slot.replace(Some(initial))));
    body()
}

#[cfg(test)]
#[path = "tab_icons_tests.rs"]
mod tab_icons_tests;
