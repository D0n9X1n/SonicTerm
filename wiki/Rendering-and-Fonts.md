# Rendering and Fonts

[简体中文](Rendering-and-Fonts-zh-CN)

Follow styled cells through fonts, atlases, GPU/CPU drawing, and retained-frame
damage. For adapter selection and pacing, see [Rendering Modes](Rendering-Modes);
for allocation limits and accounting, see [Memory](Memory).

### Pipeline and ownership

```mermaid
flowchart LR
    grid["styled grid cells"] --> runs["style and cluster runs"]
    runs --> shape["FontStack + HarfBuzz shaping"]
    shape --> fallback["fallback face resolution"]
    fallback --> raster["DirectWrite or FreeType rasterization"]
    raster --> glyphAtlas["CPU glyph atlas"]
    media["decoded inline media"] --> imageAtlas["CPU image atlas"]
    glyphAtlas --> presenter{"Windows software presenter?"}
    imageAtlas --> presenter
    presenter -- yes --> cpu["compose full BGRA frame from CPU atlases and instances"]
    cpu --> gdi["GDI present"]
    presenter -- no --> upload["dirty-rectangle uploads"]
    upload --> gpu["draw instances into retained GPU frame"]
    gpu --> blit["blit to swapchain and present"]
```

`sonicterm-render-model` is the renderer-independent boundary. For each visible
pane, the app supplies a `FramePane` with a frozen grid, pane rectangle, viewport,
cursor, focus, scrollbar, broadcast, and inline-image state. It passes UI
state as explicit arguments. `sonicterm-gpu::core::GpuRenderer` owns frame
assembly and dispatches its private presenter. Grid, config, and UI types reach it
through the unchanged whole-crate `render_model::boundary` re-exports. Font fallback
runs inside FontStack; the renderer attaches no loader of its own.

Main and child windows project installed text snapshots on `RedrawRequested`.
Neither probes nor locks a parser. Each visible pane's image store supplies its
list and revision together through `try_snapshot`. A busy store defers the whole
frame. `FramePlan` fixes clips and viewport row slots before shaping.
`GpuRenderer::render_snapshot_releasing` borrows the panes for assembly and
releases the image snapshots before presentation. CPU atlas and cache updates
remain stateful.

### Complete-row alignment

Each pane moves only the leftover fraction of a terminal row above its text grid,
keeping complete rows against configured bottom padding. The offset uses whole
physical pixels, so a subpixel remainder may stay below. Font size, line height,
PTY dimensions, and configured padding are unchanged. A resource-limited smaller
grid does not absorb whole unused rows; a grid already taller than its truncated
pixel rectangle is not shifted farther down.

Text backgrounds, glyphs, cursor, selection, links, inline media, and terminal IME
share the planned grid origin. Pane chrome, focus flash, scrollbars, splitters,
and the bottom tab bar retain their unshifted geometry. Margins do not address a
terminal cell. Resize, DPI, font, and padding changes invalidate the old layout.

### Font discovery and matching

`sonicterm-engine::FontStack` adapts `sonicterm-font` to the renderer. The
configured primary family defaults to the platform's own monospace face: Menlo
on macOS, Cascadia Mono on Windows, and fontconfig's `monospace` on Linux.
SonicTerm bundles no text face. Matching includes
family, style, weight, stretch, face index, variation, and codepoint coverage.
Malformed, missing, or out-of-range variable-font metadata falls back to the
base OS/2 weight and width instead of aborting.

Platform discovery stays behind `FontLocator`:

- macOS uses CoreText fallback and font URLs. When CoreText's face cannot be
  opened or does not cover a character, a generic list takes over: Menlo, the
  system cascade for the user's languages, Apple Symbols, and Hiragino Sans GB,
  Songti SC and Arial Unicode MS for simplified Chinese. CoreText's Chinese face
  on macOS 15, PingFang, is an `hvgl` collection that FreeType opens through HVF
  only on macOS 15.4 and later; below that it fails to open and those families
  serve Chinese;
- Windows uses DirectWrite/GDI descriptors and raw font extraction;
- other Unix systems use Fontconfig and restrict candidates to monospaced,
  dual-width, or character-cell faces.

After the configured primary family come the families listed in `[font] fallback`, in
their order. Behind them, the code-owned fallback list
(`config::DEFAULT_MONOSPACE_FAMILIES` in `sonicterm-font-config`) tries every
platform default monospace family the primary is not (Menlo; Cascadia Mono, then
Consolas; or `monospace`), then the bundled Symbols Nerd Font Mono and Noto Color
Emoji. A family listed in `[font] fallback` keeps that place when it is also built in.
Terminal text and the tab-title, palette-footer, and status-line views
share that chain and the OpenType features in `[font] features`, because they are
views of one body stack.

```mermaid
flowchart LR
    primary["Configured family"] --> listed["Families in [font] fallback"]
    listed --> defaults["Platform default monospace families"]
    defaults --> symbols["Bundled Symbols Nerd Font Mono"]
    symbols --> emoji["Noto Color Emoji"]
    emoji --> system["Background system fallback"]
```

When the configured family is not installed, the first platform default that
loads supplies text and cell metrics, never the symbols or emoji font, and it is
then tried before the listed fallbacks. A listed fallback that is not installed is
skipped and named once per process; where Fontconfig offers another font under that
name, that font is not used. The log
names the missing family and the face used instead at error level, once per
process; a missing platform default, such as Cascadia Mono on a Windows release
without it, is logged once at info level instead. Because configured font
directories are searched before native discovery, the bundled symbols file wins
over an installed copy of the same family. If no loaded face
covers a codepoint, a background resolver finds a
platform font and appends it to that `FontStack`. Automatic resolution ranks a
font containing an OpenType `MATH` table after text fonts. It does not exclude
that font: it may still supply a codepoint no text font covers. A family named
explicitly in `[font]` remains authoritative whether or not it contains `MATH`.

The first time the font picker opens, a `sonicterm-font-catalog` worker
enumerates the installed font files through the platform locator and keeps each
family whose first face sets every ASCII letter and digit with one shared advance.
The advances are measured because some monospace faces, such as Monaco, leave the
`isFixedPitch` flag clear; icon fonts lack the letters and stay out. Startup never
enumerates, and later opens reuse the catalog. The worker logs `font catalog ready`
at info level with the number of monospace families. At startup, when the config
names no family and the platform default is the live family, the family of the face
the body stack resolved for regular text becomes the session family and baseline,
in memory only, and is logged as `font family resolved`; nothing is written until
the user saves.

Packaged font directories remain attached to live and warm renderers across
font reloads. Every package carries the bundled Symbols Nerd Font Mono there
without installing it system-wide.

### Tab-title process icons

A manual rename sets the tab label’s body. Otherwise a nonblank OSC 1 name wins
on the tab, but not in the window caption. For the automatic title, a nonblank
OSC 0/2 title beats the working directory for foreground `rmux`, `tmux`, `screen`
or `herdr`. Other processes prefer the directory’s last two nonempty components.

Redraw compares the generated title with the stored text before building a new
string. It still checks the source pane, privilege warning and current icon policy
when the text is unchanged.

When the OS supplies a foreground executable, `normalize_proc_name` takes its
basename across `/` and `\\`, removes one login-shell `-` prefix and one
case-insensitive `.exe` suffix, and applies ASCII lowercase. The UI then performs
an exact alias lookup; it does not parse arguments, terminal output, or window
titles. Unknown processes use the folder glyph U+F07B when a working directory
is known, and the terminal glyph U+F120 otherwise.

On macOS, the probe reads the tty's foreground process group from process
metadata. When the shell owns that group, it names the shell. Otherwise it
prefers the deepest foreground-group descendant whose stdout reaches that tty,
then stdin, then group membership alone. Permission-restricted descriptors remain
eligible in their tier. This keeps piped helpers from replacing the interactive
program's icon. Missing tty metadata uses the deepest-descendant fallback.
Windows uses its deepest-leaf process probe. Linux has no foreground probe;
a direct launch can still use its launched program's icon, otherwise it uses the
folder or terminal fallback.

The built-in table below applies without config entries. `[tab_icons]` holds only
user overrides; an exact executable override wins over its family-key override.
See [Configuration](Configuration#tab_icons) for validation and reload behavior.
A CLI whose executable is `node` or `python` keeps that runtime's icon; the probe
does not infer a script's product name. Short executable names can be shared by
unrelated programs, so their mapping can be overridden.

When the SonicTerm process itself has elevated operating-system privilege, every
tab also shows a separate, non-animated lock badge. Windows derives that global
state from the current process token; macOS and Linux use effective user ID zero.
A regular Windows SonicTerm also shows the badge only on a tab whose current
foreground descendant has an elevated token. Each pane caches its foreground
process for 500 ms. Frames and the Windows timer only set demand; the
`sonicterm-fg-probe` worker samples off the event-loop thread, on Windows from one
process-table snapshot per batch, and recognizes the actual `gsudo.exe` broker in
the selected descendant path when UIPI prevents direct access to its
high-integrity child token. A result shows one event later, and only if the pane's
process identity is unchanged and its child has not exited. Accepted input
guarantees a sample 500 ms later, and while a per-tab warning is visible a
separate warning wake samples every 500 ms until control returns to the regular
shell; a child exit clears the name and warning at once. Unchanged samples do not
repaint and idle tabs do not poll.

Agent-created and user-created panes use the same foreground-program icon.
There is no separate ownership ring or alert dot in the tab title, and neither
reserves extra width. Program-status glyphs, including the green Done check,
command badges and privilege locks remain. Alert state, navigation, status-line
alerts and screen-reader announcements are independent of these decorations.

The privilege badge is vector chrome built from quads, not a font glyph or title character.
Its background uses the theme's ANSI danger red and its lock geometry selects
black or white for linear-light contrast, so active, inactive, hovered,
custom-colored, light, dark, and high-contrast tabs keep the same warning
treatment. A dragged source tab applies the normal source alpha to the complete
badge.

The badge never replaces or recolors the foreground-process icon. It is not stored
in `Tab.title`, `auto_title`, or `custom_title`, so OSC titles and manual renames
cannot remove or persist it. Privileged layout reserves the badge width and gap
before shortening only the title suffix; the `#N` identity and process icon remain
at the front whenever they fit. Main and torn-out windows paint the same
process-level state through both GPU and Windows software rendering. This tab
chrome does not modify executable resources, native window icons, taskbar, Dock,
application-switcher, or package icons.

These are Private Use Area codepoints supplied by the bundled Symbols Nerd Font
Mono:

| Family key | Exact executable aliases | Bundled glyph | Codepoint |
| --- | --- | --- | --- |
| `default` | Fallback only | `fa-terminal` | U+F120 |
| `folder` | Fallback only | `fa-folder` | U+F07B |
| `claude` | `claude`, `claude-code` | `cod-claude` | U+EC82 |
| `codex` | `codex` | `cod-openai` | U+EC81 |
| `copilot` | `copilot`, `github-copilot`, `github-copilot-cli` | `cod-copilot` | U+EC1E |
| `gemini` | `gemini` | `md-star_four_points` | U+F0AE2 |
| `cursor` | `cursor-agent`, `cursor` | `cod-cursor` | U+EC5C |
| `devin` | `devin` | `cod-robot` | U+EC20 |
| `agy` | `agy` | `md-orbit` | U+F0018 |
| `cline` | `cline` | `md-console_line` | U+F07B7 |
| `omp` | `omp` | `cod-layers` | U+EBD2 |
| `mastracode` | `mastracode` | `md-matrix` | U+F0628 |
| `opencode` | `opencode` | `fa-codepen` | U+F1CB |
| `pi` | `pi` | `md-pi` | U+F03FF |
| `kimi` | `kimi` | `md-alpha_k_box` | U+F0B12 |
| `kiro` | `kiro`, `kiro-cli` | `cod-wand` | U+EBCF |
| `droid` | `droid` | `md-android` | U+F0032 |
| `amp` | `amp` | `md-flash` | U+F0241 |
| `grok` | `grok` | `cod-lightbulb` | U+EA61 |
| `hermes` | `hermes` | `md-feather` | U+F06D3 |
| `kilo` | `kilo`, `kilocode` | `md-gauge` | U+F029A |
| `qodercli` | `qodercli` | `md-qrcode` | U+F0432 |
| `qwen` | `qwen` | `fa-cubes` | U+F1B3 |
| `letta` | `letta` | `md-cube_outline` | U+F01A7 |
| `maki` | `maki` | `cod-compass` | U+EBD5 |
| `muse` | `muse` | `cod-music` | U+EC1B |
| `zsh` | `zsh` | `dev-ohmyzsh` | U+E84F |
| `bash` | `bash` | `dev-bash` | U+E760 |
| `fish` | `fish` | `fa-fish` | U+EE41 |
| `sh` | `sh`, `dash` | `cod-terminal` | U+EA85 |
| `pwsh` | `pwsh`, `powershell` | `cod-terminal_powershell` | U+EBC7 |
| `cmd` | `cmd` | `cod-terminal_cmd` | U+EBC4 |
| `vim` | `vim`, `vi`, `nvi` | `custom-vim` | U+E62B |
| `neovim` | `nvim` | `custom-neovim` | U+E6AE |
| `vscode` | `code`, `code-insiders`, `codium`, `vscodium` | `dev-vscode` | U+E8DA |
| `emacs` | `emacs`, `emacsclient` | `dev-emacs` | U+E7CF |
| `nano` | `nano` | `dev-nano` | U+E838 |
| `ssh` | `ssh`, `mosh` | `md-ssh` | U+F08C0 |
| `tmux` | `tmux` | `cod-terminal_tmux` | U+EBC8 |
| `rmux` | `rmux`, `herdr` | `md-view_quilt` | U+F0574 |
| `screen` | `screen` | `cod-screen_full` | U+EB4C |
| `git` | `git`, `lazygit`, `tig` | `fa-git` | U+F1D3 |
| `github` | `gh`, `hub` | `oct-logo_github` | U+F470 |
| `gitlab` | `glab` | `dev-gitlab` | U+E7EB |
| `rust` | `cargo`, `rustc`, `rust-analyzer` | `md-language_rust` | U+F1617 |
| `python` | `python`, `python3`, `ipython`, `pip`, `pip3` | `md-language_python` | U+F0320 |
| `go` | `go`, `gofmt`, `gopls` | `dev-go` | U+E724 |
| `java` | `java`, `javac` | `dev-java` | U+E738 |
| `maven` | `mvn`, `mvnw` | `dev-maven` | U+E82C |
| `gradle` | `gradle`, `gradlew` | `dev-gradle` | U+E7F2 |
| `ruby` | `ruby`, `irb`, `bundle`, `bundler`, `gem`, `rails` | `dev-ruby` | U+E739 |
| `php` | `php`, `php-fpm` | `dev-php` | U+E73D |
| `composer` | `composer` | `dev-composer` | U+E783 |
| `lua` | `lua`, `luajit` | `dev-lua` | U+E826 |
| `swift` | `swift`, `swiftc` | `dev-swift` | U+E755 |
| `zig` | `zig` | `dev-zig` | U+E8EF |
| `dotnet` | `dotnet` | `dev-dotnet` | U+E77F |
| `node` | `node`, `nodejs` | `dev-nodejs` | U+E719 |
| `npm` | `npm`, `npx` | `dev-npm` | U+E71E |
| `pnpm` | `pnpm` | `dev-pnpm` | U+E865 |
| `yarn` | `yarn`, `yarnpkg` | `dev-yarn` | U+E8EC |
| `deno` | `deno` | `dev-denojs` | U+E7C0 |
| `bun` | `bun` | `dev-bun` | U+E76F |
| `make` | `make`, `gmake` | `md-hammer_wrench` | U+F1323 |
| `cmake` | `cmake` | `dev-cmake` | U+E794 |
| `ninja` | `ninja` | `md-ninja` | U+F0774 |
| `docker` | `docker`, `docker-compose` | `dev-docker` | U+E7B0 |
| `podman` | `podman` | `dev-podman` | U+E866 |
| `kubernetes` | `kubectl`, `k9s`, `minikube` | `dev-kubernetes` | U+E81D |
| `helm` | `helm` | `dev-helm` | U+E7FB |
| `terraform` | `terraform`, `tofu`, `opentofu` | `dev-terraform` | U+E8BD |
| `ansible` | `ansible`, `ansible-playbook` | `dev-ansible` | U+E723 |
| `pulumi` | `pulumi` | `dev-pulumi` | U+E873 |
| `aws` | `aws` | `dev-amazonwebservices` | U+E7AD |
| `azure` | `az`, `azure` | `dev-azure` | U+E754 |
| `gcloud` | `gcloud` | `dev-googlecloud` | U+E7F1 |
| `cloudflare` | `cloudflared`, `wrangler` | `dev-cloudflare` | U+E792 |
| `vercel` | `vercel` | `dev-vercel` | U+E8D3 |
| `netlify` | `netlify` | `dev-netlify` | U+E83C |
| `postgres` | `psql`, `postgres`, `postmaster` | `dev-postgresql` | U+E76E |
| `mysql` | `mysql`, `mysqld` | `dev-mysql` | U+E704 |
| `mariadb` | `mariadb`, `mariadbd` | `dev-mariadb` | U+E828 |
| `redis` | `redis-cli`, `redis-server`, `redis-sentinel` | `dev-redis` | U+E76D |
| `sqlite` | `sqlite`, `sqlite3` | `dev-sqlite` | U+E7C4 |
| `mongodb` | `mongo`, `mongod`, `mongosh` | `dev-mongodb` | U+E7A4 |
| `monitor` | `top`, `htop`, `btop` | `md-chart_areaspline` | U+F0127 |
| `pager` | `less`, `more`, `man` | `md-book_open` | U+F00BD |
| `homebrew` | `brew` | `dev-homebrew` | U+E7FD |
| `nix` | `nix`, `nix-shell` | `md-nix` | U+F1105 |

### Shaping and fallback

HarfBuzz shapes style runs into glyph ids, clusters, advances, and offsets.
Clusters are mapped back to terminal columns. Within one cluster, glyph placement
uses the running HarfBuzz pen plus each glyph's horizontal and vertical offsets;
the next cluster resets that pen to its lead terminal cell. Missing clusters are
retried with successive fallback faces; final notdef or replacement output is
used instead of stopping the application.

A left-to-right run of printable ASCII whose result has one glyph for every byte,
in order and none missing, is converted directly: each glyph takes one cell. The
shaper still runs first and its glyphs decide, so a ligature that merges bytes,
a missing glyph or a reordered cluster takes the general cluster handling.

Frame shaping never waits for fallback discovery. A character no loaded face
covers is scheduled once on the configuration's fallback worker and draws as
notdef until a later frame merges its face. Each frame shape only tries the
lock on the worker's pending handles: when the lock is free, published faces
are merged and the run is shaped again; when the worker holds it, the frame
shapes with the faces merged so far. One call shapes a run at most
`MAX_FRAME_SHAPE_ATTEMPTS` (8) times, and past that the run is an error for that
frame only; the next frame starts over. Explicit callers outside the frame path
may still wait for the worker.

After the worker releases the pending-handle lock it bumps its fallback notice's
generation, and at most one `FontFallbackReady` event per notice is undelivered.
The handler requests one frame for a visible window and only marks a hidden one.
Each frame calls `begin_frame_fonts` once, before tab widths and the frame key:
when the notice or generation differs from the one last applied, it clears the
row and line-quad caches and the frame key, bumps the style revision, drops the
atlas's missing-glyph entries and the preedit cache, bumps the tab-title width
epoch, empties the chrome-run cache, and counts `font_fallback_applies`. A face
merged during a frame can draw its real glyph while a title measured earlier in
that frame keeps notdef's width; the next applied generation corrects it.

The worker also keeps what it could not cover. When the platform locator, the
font directories (if searched) and the built-in faces all ran without error, the
codepoints no face covered join the notice's unresolved set; when any stage
failed, they join a separate lookup-failed set instead, and the failure is
logged with its stage. Codepoints a request covered leave both sets. Each set
keeps at most 4,096 codepoints and then flags overflow. A result carries the
face epoch it was scheduled under; `config_changed` resets the sets to the new
epoch, so a request that finishes after a reload publishes nothing. A change
bumps the set's revision and posts the same wake as a face publication without
moving the generation, so it never triggers a font apply. The
`warn_about_missing_glyphs` line counts only unresolved codepoints.

The renderer keeps, per pane and row slot, the distinct tofu characters (at most
64) of the row it presented there, tagged with the row's content key and the
applied fonts, and commits them only when the frame presents. A partial frame
keeps the rows it did not redraw; a slot that now shows another row, a released
pane and a font apply drop their records. `presented_missing_glyphs`
intersects these records with the unresolved set, which it rereads only when
the revision moved, so tofu from a pending fallback, a glyph that rasterized
nothing or a tile too large to place is never counted. The status line's
`glyphs` segment shows that count; which characters are unresolved depends on
the installed fonts and the platform locator.

The renderer shapes through two frame entry points, `FontStack::shape_text_for_frame`
and `measure_text_width_for_frame`. Each `FontStack` memoizes its face per
bold/italic style, so a warm stack shapes without cloning a text style or hashing
a loaded-font key. The memo is valid while the shared `FontConfiguration`'s
`face_epoch` is unchanged. `config_changed` bumps the epoch right after it drops
the loaded faces and before it reloads the font directories, and
`change_scaling` bumps it beside its own clear; every clone and `with_font_size`
view of the stack compares against that shared epoch, so a replacement made
through one is seen by all. A fallback merge extends the same face in place and
does not move the epoch, so a memoized face shapes with the merged handles. Tab
titles and the search overlay's icon and label are shaped once per key and then
drawn from kept runs (see [Row and shape caches](#row-and-shape-caches)).

`FontStack::resolved_family` uses the same regular face memo. It copies only the
first resolved family name, not the fallback handles. It returns `None` if no
face resolves.

The atlas distinguishes a missing glyph from an empty one. A character no face
resolves is cached as missing and draws a one-pixel outline box: one cell in
the terminal grid, and one advance wide and one ascent tall in chrome text,
clipped like a glyph. An empty tile, such as a space, only advances the pen.

The printable-ASCII fast path bypasses HarfBuzz only when the run has no
combining extras, wide-cell flags, or common ligature participants. The guarded
characters are:

```text
= ! < > - _ : | & *
```

On this path each character is looked up alone, so a feature in `[font] features` that
replaces one character applies, and one that joins these characters, such as `dlig`
or `frac`, does not.

Combining marks and variation selectors stay with their shaped cluster. Wide
characters and multi-cell ligatures retain their natural advances and offsets.
Fallback replacement glyphs keep the original cluster coordinates.

Windows system fallback encodes complete UTF-16 and counts mapping positions,
remaining lengths, and locale spans in code units. Supplementary characters stay
as surrogate pairs. Zero, out-of-range, or split-surrogate mapping progress
fails the entire native fallback request without returning partial candidates;
the caller reports failure and continues its remaining configured locators.
Successful requests return candidates deduplicated in first-encounter order.

Each render attempt can keep up to two unused discovered fallback faces open,
even with timing off. Reuse requires the same shaper slot, variation, FreeType
load flags, point size and DPI. Every run still shapes in fallback order. Failed
opens are not cached. Configured faces and faces that supply a cluster stay
resident. When DPI changes, resident faces refresh their FreeType load flags.
Unless overridden, shaping uses unhinted advances at 100 DPI and above.
A face that supplies a cluster frees its reservation. Outside an attempt,
or when both reservations are taken, other unused faces unload immediately.

An incompatible access, including a metrics lookup on that slot, releases the
unused pair first. Shaper replacement, nested entry and attempt exit (including
errors and unwinding) also release it. The shaper owns the native objects; the
attempt holds only a weak reference and slot identity. Actual unloads count
against the owning attempt before its diagnostic summary.

At `render_timing=debug`, `body shape attempt` reports once per renderer attempt, including
attempts that do not present. `body_runs` counts only body style runs that reached shaping
after a row-cache miss, not replays, fast ASCII or chrome. `unique_keys` and `repeat_runs`
compare the run text, bold and italic within that attempt, regardless of color or position.
Only 256 keyed 64-bit fingerprints are retained; collisions are possible. Once full, known
repeats still count and each unknown observation adds to `untracked_runs`. These are not
cache hit rates. No text, fingerprints or font paths are logged by this diagnostic.

`body_row_hits` divided by `body_row_hits + body_row_misses` gives the row-cache
hit rate when there were lookups. `body_native_calls` / `body_native_ns` count only
HarfBuzz calls inside the materialized body runs, including recursive fallback.
The time is elapsed, not CPU time. Compare runs under the same font generation
and style. Repeated text is not proof that a cached result could be reused.

`native_calls` / `native_ns` measure the HarfBuzz shape calls themselves. `cold_opens` /
`cold_open_ns` measure attempts to populate empty shaper face slots, including failures,
not warm lookups. These two intervals do not overlap; both include work from **any**
synchronous shaper use inside the attempt, not just the counted body runs. Neither includes
background discovery or accounts for all inclusive shaping time. `applied` marks the first
attempt carrying a fallback generation change. A separate `fallback generation clear`
event reports `glyph_entries` and `quad_entries` immediately before those caches are
cleared, with the same `notice_id` and `generation` fields; entries cleared are not rows
subsequently rebuilt. Disabled diagnostics perform no extra hashing, allocation or clock
reads. Use laps logs for attribution, not shipping latency: observation hashes each eligible
run and cold candidate and takes a clock pair per measured native operation.

For empty slots a separate set keeps up to 256 keyed 64-bit candidate fingerprints
per attempt. The key includes the source (disk path or backing allocation), face
index, variation, shaper instance and DPI. It distinguishes load contexts, not
unique files across shapers. Address reuse and hash collisions can conflate
candidates. The log emits neither addresses nor fingerprints. `cold_first` counts
admitted candidates, `cold_repeats` counts known reopens even after saturation,
and `cold_untracked` counts unknown attempts beyond the cap, not unique faces.
Their sum is `cold_opens`, including the `cold_failures` subset. A warm hit is
not an open. `discovered_unloads` counts discarded discovered faces, not failed
opens. Repetition alone does not establish safe reuse; the diagnostic neither
retains faces nor changes fallback order.

Raw shaping text and collections use the explicit `sonicterm_font::payload`
TRACE target. Opt-in sinks can record them; crash history cannot. Safe fallback
errors retain stage and size/count diagnostics rather than the affected text.
White foreground and untinted color glyphs are normal rendering and produce no
routine per-glyph warning. Genuine atlas and presentation diagnostics remain.

Bold and italic select a face. Foreground color does not split shaping runs.
For each body run that needs shaping, the renderer counts UTF-8 bytes, including
combining marks, to reserve the text and one source column per byte. The ASCII
fast path skips both buffers.
After shaping, the renderer resolves theme defaults, 256-color indices, and
24-bit RGB. Inverse swaps foreground and background. Dim blends foreground 45%
toward the effective background in stored sRGB-encoded space before draw values
are converted as required for the sRGB surface or CPU blend.

Backgrounds are quads, not glyphs. Adjacent equal non-default backgrounds are
coalesced. The default background comes from the damage clear. Underline runs
become single, double, curly, dotted, or dashed quads. An explicit SGR 58 color
wins; otherwise underline uses foreground color. GPU line endpoints travel in
geometry parameters separate from HSV color transforms, so a curly underline's
shape cannot alter its resolved color.

Strikethrough (SGR 9) draws one bar through the middle of each struck run, as thick as a
single underline and in the color the struck glyphs draw with: the cell foreground after
inverse, dim and the pane's program colors, so an inverse cell's bar stays visible. SGR 58 colors
only underlines. A run reaching the row's right edge covers a wide glyph's both columns. An
overline (SGR 53) is the same bar along the top of the cells.

Concealed text (SGR 8) shows only its background: no glyph, underline, strikethrough or overline is
built for it, so it is blank on the GPU and on the Windows CPU path, and in rows replayed from the
cache. Its characters stay in the grid, so selection and copy return them. The parser also stores a
blink flag; the current terminal renderer has no flag-specific draw branch for it.

Reverse video (`CSI ? 5 h`, DECSCNM) swaps the pane's two default colors, the program's or the
theme's, until `CSI ? 5 l`. The pane's fill, default-colored text and inverse cells follow; explicit
colors stay, and so do the colors that OSC 10 and OSC 11 report. A cursor without a program color
draws in the swapped foreground, so it stays visible. The change gives the pane's colors a new
generation, so the whole window repaints once each way.

### Rasterization

Windows uses DirectWrite natural-symmetric ClearType rasterization with grid
fitting disabled, preserving outline alignment instead of independently snapping
font hints. Color-capable faces use the existing FreeType color path rather than
losing their artwork in a ClearType mask; other DirectWrite failures also fall
back to FreeType. macOS and other Unix systems use FreeType. FreeType
supports monochrome, grayscale, LCD subpixel, BGRA color strikes, and
COLR/SVG handoff. HarfBuzz/COLR paint paths use Cairo-backed drawing for layered
color glyphs and linear, radial, and sweep gradients. Cairo has no sweep
gradient, so a sweep is colored pixel by pixel from each pixel's angle around
its center and painted as an image under the clip. That keeps it independent
of Cairo's mesh rasterizer, which some Cairo builds (Ubuntu 26.04's 1.18.4)
draw with whole quadrants wrong. A gradient whose color line carries no usable
stop paints nothing, and a malformed or extreme sweep costs one color lookup
per pixel rather than unbounded work. A COLR face needs valid CPAL color entries; its palette labels,
entry labels and flags are optional. A version-0 CPAL table, such as Noto Color
Emoji's, has none of them and still renders: an absent label reads as an empty
name and absent flags as 0. A present label is a name ID: it resolves to the
face's name record with that ID, chosen by the same language rule as font names,
and an ID with no record reads as an empty name. A COLRv1 glyph's ClipBox, when
present, is applied as an outer clip in device pixels around its whole paint graph,
composited groups included, so a graph Cairo cannot bound on its own, such as a
gradient composited with `In`, still rasterizes inside its ClipBox. The ClipList is
optional: a glyph without a ClipBox rasterizes unclipped, bounded by its own paint,
and an unbounded graph without one has no finite rendering, so it fails with an
error naming the missing ClipBox. FreeType reports a missing ClipBox and an error
reading one with the same status, so SonicTerm treats both as no ClipBox and tries
the unclipped rendering, still subject to the same bounds checks. Its bitmap is
rounded outward to whole pixels.

The FreeType COLRv1 path draws each PaintComposite in a group of its own, backdrop
first, and then paints the result over the layers below. So an operator such as
`SRC_IN` changes only its own backdrop. A font's paint graph may refer to itself or
reach one paint along many paths, so each glyph's walk is bounded: at most 64 nested
paints, and at most 262,144 paints, contour segments and gradient stops together. A
graph past either limit fails as an error naming the limit, and nothing of it is
drawn. Branches that share a paint are valid.

The FreeType COLRv1 path keeps every paint operand in font units. PaintGlyph
contours load unscaled and untransformed, gradient anchors and radii stay as
the font gives them, and FreeType's included root
transform, built from the face's size and transform, is the only mapping to
device pixels. So a gradient stays in place inside its contour at every size,
and synthetic italic shears contours and gradients once, as it shears the
ClipBox. These contours are never hinted, and synthetic bold does not embolden
them. Unscaled loading has two FreeType limits: a variable font's outline
coordinates come back rounded to whole font units, and a "tricky" font, whose
outlines depend on hinting instructions, can load meaningless unscaled
contours.

`sonicterm-font::{ftwrap,hbwrap,fcwrap}` owns safe lifetimes around raw handles
from the generated FreeType, HarfBuzz, and Fontconfig binding crates. Each
native allocation is paired with its matching destroy function. Embedded bitmap
strikes are loaded metrics-first and checked against the glyph allocation budget
before their pixels are decoded.

For font glyphs, `RasterTile::offset_x` is measured from the horizontal pen
origin, positive rightward; `RasterTile::offset_y` is measured from the baseline,
positive downward. `FontStack` converts `bearing_x` and negated `bearing_y` to
these pixel offsets, and `GlyphAtlas` copies them into `GlyphInfo::px_offset`.
The terminal grid anchors the pen at the cluster's lead-cell left edge and adds
the cell baseline position to the vertical offset; shaped advances and offsets
are applied separately. Chrome text uses its running pen and baseline, scaling
the raster offsets to the requested text size. Block glyph and inline-image
producers set both offsets to zero; their rendering paths ignore them and use
cell or image rectangles instead.

BGRA color bitmaps crop to half-open nontransparent bounds, preserving the final
ink row and column. Crop origin translates bearings by `+crop_x` and `-crop_y`,
not by a size ratio. Owned channel conversion, premultiplication, color/scaled
flags, and allocation caps are unchanged. A fully transparent nonempty bitmap
keeps its original dimensions and bearings and remains a valid blank glyph
through FontStack and atlas insertion, not a missing-glyph sentinel.

Standalone status circles `⏺` (U+23FA), `◯` (U+25EF), and `●` (U+25CF) receive
one targeted fit when the shaped cluster occupies one non-wide cell and has no
combining or variation-selector extras. The tile scales uniformly to the largest
aspect-preserving rectangle inside the cell and is centered on both axes.
Ordinary text, composite clusters, wide glyphs, custom block glyphs, and
multi-cell ligatures keep their natural raster geometry. The same producer-built
rectangle is used by GPU and Windows software presentation.

### Font file bytes

During discovery, FreeType reads static face metadata from the open face.
Variable fonts keep their named instances. If enumeration fails, the parser
reopens the base face so a partial instance change cannot affect its metadata.

Ordinary fonts stream from disk. The FreeType callback serves a requested range
from that stream’s read-ahead buffer only when the whole range fits. Otherwise
it seeks to the requested offset and reads from there. A font face whose table directory lists an `SVG `, `COLR`
or `hvgl` table is different, because FreeType extracts those tables (and
`CPAL`) whole and keeps them for the face's life; on a callback stream every face
would hold its own copy of tables that can be tens of megabytes. Such a file is opened once,
whole, as one shared, immutable buffer per file generation (canonical
path, length, modification time and, on Unix, device and inode; Windows uses
path, length and modification time). Every FreeType face on it opens as a memory
stream, so the colour tables point into that buffer instead of being copied. A HarfBuzz blob
needs a whole font, so every blob, including the lazy SVG/COLRv1 painter, wraps the shared
buffer, whatever tables the font has. The painter uses exactly the bytes its FreeType face opened, even if the
file is replaced or deleted on disk afterwards.

On macOS and Windows a file of at least 1 MiB is mapped instead of read, so its pages cost memory
only while they are used. The mapping must never change while a face reads it. On macOS nothing can
write to the read-only system volume, so its fonts are mapped directly. Any other font may
be rewritten or truncated by its owner. SonicTerm maps a private copy-on-write
clone of it, made in the temporary folder and unlinked at once. If the file system
cannot clone the font, or the mapping fails, the font is read into memory. Windows maps an installed
font, one in `%SystemRoot%\Fonts` or `%LOCALAPPDATA%\Microsoft\Windows\Fonts` on the system's disk. It keeps
the file open so that no program can write it until the last face closes; it can still be renamed or
deleted. Every other font, and one someone is writing, is read into memory: holding it could block the
update of the program it belongs to, and a removed disk or a lost network would end the process. A smaller file, and every font on
Linux, is read into memory.

The decision is made per face from a bounded read of the sfnt table directory
(the `ttcf` header and the requested face's offset for a collection, then at most
256 table records). A malformed or unreadable directory counts as none of those
tables and keeps the callback stream. The cache holds only weak references: the
buffer is freed when the last face and blob using it close, and a file changed on
disk is a new generation with a fresh buffer. Faces themselves are not shared.
FreeType does not open ordinary fonts on a shared buffer, because holding every font file whole, large
CJK collections included, costs more memory than the whole-kept tables would save.

### Native source versions and configuration

The source-pinned stack is FreeType 2.15.0, HarfBuzz 15.1.0, libpng 1.6.59,
and zlib 1.4. All four are plain upstream releases with no carried fixes. The
exact release commits, archive SHA-256 values, selected paths and the resulting
source-tree hashes are in `scripts/native-dependencies.json`. Cairo remains an external platform dependency;
this inventory does not pin Cairo or imply a self-contained macOS bundle.

FreeType configuration is generated outside the vendored tree. It enables error
strings, external zlib, PNG glyphs, long PCF family names, subpixel rendering,
and the supported boolean subpixel-hinting option. Upstream defaults stay in
effect for the other options. FreeType's HVF driver renders `hvgl` fonts such
as PingFang through Apple's `libhvf`, so it is macOS-only. On a macOS target
whose SDK (`SDKROOT`, else `xcrun --sdk macosx --show-sdk-path`) ships
`usr/include/hvf/Scaler.h` and `usr/lib/libhvf.tbd`, the build enables
`FT_CONFIG_OPTION_HVF`, defines `HVF_RUNTIME_AVAILABLE`, and links the system
`libhvf`. The driver calls it only behind `__builtin_available(macOS 15.4, *)`,
and the deployment target is 15.0, so the library is a weak dylib: on macOS 15.0
to 15.3 the app launches and `hvgl` faces fail to open. The build stops when HVF
is available but `MACOSX_DEPLOYMENT_TARGET` is unset or at least 15.4, because
the check would fold away and the load would become strong. An SDK without the
header keeps upstream's disabled stub, which rejects every face, with a Cargo
warning; `SONICTERM_REQUIRE_HVF=1`, set in the macOS CI and release jobs, makes
that a build failure and makes the PingFang render test fail instead of skipping.
Linux and Windows always compile the stub. Missing, repeated, or
unexpectedly valued definitions fail the build; a C compilation probe also
checks that preprocessing leaves each option enabled. The removed historical
numeric hinting transformation is not restored. Cargo watches the native source
and configuration inputs; builds neither fetch sources nor initialize submodules.

The checked-in Rust bindings are regenerated with bindgen-cli 0.71.1. Both
regeneration scripts use the native build's configuration generator and put its
header before upstream includes, so bindgen and the compiled library see the same
FreeType options. Regeneration preserves fixed-width integer overrides, fixed-point wrappers, explicit unsafe
blocks, and sibling test declarations. Native version tests check the actually
linked FreeType/HarfBuzz releases, including the FreeType span ABI (signed `x`,
unsigned `len` and `coverage`).
Update and verification commands are in
[Repository and Toolchain](Repository-and-Toolchain#native-dependency-maintenance).

### Row and shape caches

`RowGlyphCache` stores each row's glyph records, underline runs, tofu boxes and
missing characters under `(pane id, content key)`. The content key is a SipHash,
with keys drawn once per cache, of every cell of the row in order, the column
count, the style revision, the cell size, the baseline, the raster size, whether
the software presenter draws the frame, and the row's active hover fragment. It
holds no absolute row, viewport slot, pane origin, surface extent or selection,
so a row that scrolls, moves with its pane or is selected keeps its key and
replays. Records are positioned in the row's cell grid: atlas region, colour,
raster offset and shaping offset kept apart, raster size, and the columns a glyph
spans. Hit and miss both project them at the row's current slot and origin
(cell origin, raster offset, shaping offset, status-marker fit, device-pixel
snap, NDC), so a replayed row draws the bytes shaping it again would. Each entry
also records its atlas content identity, and a lookup with another identity
misses. Random keys stop offline collision searches; a 64-bit collision is
still possible, and is the one case in which this probabilistic cache replays a
wrong row until eviction.

On a row cache miss, the temporary shaping list keeps up to 128 borrowed cells
and their original columns on the stack. Wide continuations and kitty placeholders
do not count. Longer lists use one heap allocation sized to the filtered count.

Only complete rows are admitted. A row in which the atlas refused a glyph, a
block glyph drew nothing, a style run failed to shape, or no shaper or
rasterizer was available is drawn from its local buffer and not cached; every
run is still shaped and drawn. A glyph cached as missing, whitespace and empty
non-block tiles are stable and stay admissible. On the software presenter a
block glyph rasterizes at an integer target that depends on the row's position,
so a lookup of a row holding blocks recomputes each block's target at the
current position and misses when a size differs; the new shape replaces the
entry.

Each assembly pass calls `begin_frame` once with every drawn pane's size; a pane
not drawn, or drawn at another size, is released then. Per pane, the pin phase
computes the key of every row the plan emits and pins those keys with the keys
the presented frame shows (its committed slots) before the first admission, and
eviction never removes a pinned key. Each emitted slot's key is staged, and
becomes committed only when the frame presents; any other outcome, including an
`Err` from assembly or the presenter, discards the stage. A pane holds at most
`4 × rows` entries and `4 × rows × cols` cells' worth of payload; an admission
that would pass either evicts that pane's unpinned rows, least recently used
first, to three quarters of each. A row larger than `cols` cells' worth is never
admitted. Across all panes, payload stays within 448 MiB by refusing admission
and tables, slot vectors and pin lists stay within 64 MiB by leaving a pane
untracked (it draws and caches nothing), so the cache's reported storage stays
within its 512 MiB per-renderer envelope after every change. Dirt drops no glyph
row: changed content misses by itself. `LineQuadCache` keeps one
background/decoration projection per `(pane id, absolute row)`, validated by a
row hash that includes the viewport slot and selection overlap. It reuses the
nonzero content key staged by the glyph pass for this pane and slot, including
background colors and inverse video. If the slot is empty or the pane is
untracked, it hashes the cells directly. Dirty rows invalidate their absolute
entries and the cache clears at capacity.

There is no shape-result cache below the row cache: the content-keyed row cache
already replays a repeated row, and a row it misses is shaped again. Two chrome
caches keep shaped runs outside the grid:

- **Tab titles.** A fixed table of 64 slots, indexed by tab position, keeps each
  title's fitted run. Its key is the display text, the tab font's key (family,
  size, weight, scale and stack presence), the tab-title fallback epoch, the
  raster size and the width available to the text; color is a draw argument, not
  part of the key. A warm, unchanged title draws with no shaping. A title is kept
  only when its whole-title measure, its ellipsis measure and its final shape all
  succeed, within 256 text bytes and 512 glyphs; a failed measure draws as before
  and keeps nothing. A tab at position 64 or later draws uncached, and slots at or
  past the tab count are dropped each frame. An applied fallback generation bumps
  the epoch, so a title kept with notdef misses once and reshapes with the
  merged face: the same one-frame lag the rows have.
- **Chrome runs.** A fixed table of 32 slots keeps the search overlay's icon and
  label runs, looked up by style, size, native em, stack and text with a linear
  scan; a miss on a full table replaces the least recently used entry. The badge
  width reads a run's raw shaped advance, bit for bit the width
  `measure_text_width_for_frame` gives; drawing and field geometry read the
  blank-adjusted pen advances of the same run. Admission has the same 256-byte
  and 512-glyph limits. The body stack has no epoch of its own, so an applied
  fallback generation empties this table.

A font change, a scale change and `clear_shape_cache` empty both tables beside
the row-cache invalidation, because a replaced face can keep every title key. A
theme change clears neither. The UI palette derived from the theme is kept too,
seeded at construction and derived again only when the theme's colors differ. It
is kept only while the theme's color strings total at most 4 KiB; a theme over
that is derived again on every request and never kept.

Font, theme, scale, pane identity, atlas reset, or atlas content-identity changes
invalidate the affected entries. A font or DPI change rebuilds the body, footer,
tab-title and status line font stacks together and invalidates the shared glyph atlas:

- terminal text, command-palette query/results, and ordinary chrome use the
  configured body size;
- command-palette footer, category/availability subtitles and a tab's close icon use
  `max(body - 1, 1)`;
- tab titles use `body + 1`;
- status line text uses `max(font_scale × body, 1)`, `[status_line] font_scale` (0.8 by
  default) of the live terminal font size (10.4 pt at the 13 pt default), so a zoom changes it
  with the terminal text; 1 pt is the smallest size FreeType rasterizes, so the strip never asks
  for less. A `font_scale` change rebuilds the strip's stack and resets the shared atlas.

All four stacks use the same family, DPI, and weight scale. Native raster-role
tags keep their atlas entries distinct, so a footer, tab title or status line
does not scale a cached body bitmap.

The quad cache holds about four times total visible rows and clears at capacity
or on a geometry change; the glyph cache bounds itself by the per-pane quotas and
budgets above. `remove_pane` evicts that pane's glyph then quad rows, preserving peers and
requesting table compaction. Current allocation includes table and nested-vector
capacity, not merely live lengths.

Font changes rebuild stacks, reset glyph metadata, and invalidate both row caches
and `FrameKey`. DPI changes also rebuild matching atlas uploads. Theme changes
advance style revision and mark all pane rows dirty. Accepted surface resize
replaces the retained texture and invalidates both row caches/key before grid/PTY
resize. Topology fields change the next key; topology alone does not clear rows.
Per-frame cursor, selection, search, quick-select, IME, palette, and notification
overlays are assembled separately.

### Glyph atlas

The CPU `GlyphAtlas` is a square BGRA8 texture that grows on demand up to
2048×2048 (16 MiB at four bytes per pixel), with at most 16,384 indexed
entries. A normal renderer starts at `START_ATLAS_DIM_1X` (1024, 4 MiB) at
scale factors up to 1.5 and `START_ATLAS_DIM_2X` (512, 1 MiB) above. A warm
spare window starts at the 256 floor, since it may never draw, and grows after
adoption. When a tile does not fit, the atlas doubles first: resident tiles keep
their pixel positions, their pixels are copied, their UVs are recomputed, and
one typed re-upload rectangle per tile is queued; nothing is rasterized again.
Growth advances the atlas identity, so the frame that grew it is discarded and
retried once without a reset. Eviction happens only at 2048 or at the entry
cap. The image atlas uses only the fixed-size constructors and never grows:
it starts as a 1×1 placeholder, is replaced with fixed 2048×2048 storage when
renderable media is promoted, and is demoted back to the placeholder when idle.
A shelf packer reuses freed rectangles before extending shelves. Keys include font slot, glyph id,
character, style, and native raster role.

A covered trim leaves undrained writes and pending retries intact. The first shrink
can return to the current scale start. A repeat at the same scale start requires
600 successful presents and a smaller resident replay fit with 25% headroom.
An eviction makes that replay inconclusive. Cache hits can draw without an atlas
lookup, so the policy does not treat lookup age as a visibility signal.

The normal start is sized from recorded CI measurements.
`sonicterm_text::start_size_inputs::validate_table_start` checks both start
constants, in its unit test and in the `glyph-atlas-working-set` step. It
always accepts 2048, which saves nothing, so an empty or incomplete
`START_SIZE_INPUTS` table is valid at that size. It rejects any smaller start
unless all three hold: `SIZING_ORACLE_COMPLETE` is true; the table records
every required input at that scale (the perf S9 and S12 end-of-run atlas on
macOS and Windows at scale 1, the working-set helper on both platforms and the
Windows real renderer for S9 and S12 at each scale); and the start rule over
those rows selects exactly that size.

The rule depends on where a growth would land. The perf scenarios run at scale
1 (`PERF_SCALE`), so there every row sizes the start, including the working-set
helper's superset of S9 and S12.
No perf scenario runs at scale 2, so there only the rows that measured a real
renderer decide the start (`decides_start`). The helper rows still bound growth:
each must fit within the maximum with no tofu, or the start is the maximum. A 2x
window that draws more than its start holds doubles toward 2048; a frame that
grows the atlas, once or more, is retried once. The working-set step and its local fallback
check a helper the same way (`helper_bound`): at scale 1 the start must hold its
need, and at scale 2 it must fit the maximum.

A measurement that drew any required
glyph as tofu (unresolved, resolved but not rasterized, or too large to place)
selects 2048, so it
can never justify a smaller start. Each `glyph_atlas_working_set` row reports
that count as `incomplete_glyphs`; every recorded helper row reports 0. A raster failure may
be exempted only by an entry in `RASTER_EXCEPTIONS`, applied where each failure
still names its face: the entry names the platform, raster role, face content
and index, glyph id, style and strike, never a family or a file name, and
carries the reason reviewed in the PR that added it. A face's content is
`<namespace>:sha256:<hex>`, the SHA-256 of the bytes it was loaded from, with
separate `file`, `builtin` and `memory` namespaces, so an unrelated file that
shares a reviewed file's name is never approved; the file name is kept in the
report for reading only. A failure that resolves to no face or whose face bytes
cannot be read, an unresolved character and an oversize required tile are never
exempted. The
step prints the raw failures, the approved ones with their reasons and the
unapproved rest; only the unapproved count enters `incomplete_glyphs`. The
list is empty, so every raster failure still selects 2048.

`SIZING_ORACLE_COMPLETE` is true, and recorded rows alone still cannot lower a
start: `ruled_start` needs every required input at the scale. The Windows real-renderer coverage test waits for a presented frame whose
terminal rows and chrome report no missing glyph. Both reports include a shaped
glyph that drew nothing (refused by the atlas, rasterized nothing, or too large
to place) and a tab title that never shaped. The test then checks that every
resident tile is in the helper's set at the same raster size and, for S9, that
representative emoji and CJK codepoints from the fixture's last line are
resident real tiles at both scales, found by codepoint whatever face drew them: a
system fallback face depends on which codepoints are requested together, so the
test prints each one's drawn and isolated faces as `glyph_atlas_representative`
lines rather than requiring them to match. It proves only the glyphs that frame
requested, not every glyph the helper measures. The guard was set once these
checks passed on Windows CI and the measured rows were recorded.

Each row in `START_SIZE_INPUTS` carries its provenance: run id, attempt,
measured commit, side, pull request, set, and the CI job and log line it was
copied from. `check_provenance` (run by `every_recorded_row_keeps_its_provenance`)
holds every row of one source to one run, attempt and commit, and refuses rows
mixed from two runs. Perf-end rows come from a Performance comparison's base
side. Helper and Windows real-renderer rows come either from a `push` CI run on
`main` or from a `pull_request` CI run for the change to the working set.
Record the actual checked-out commit, including a PR merge ref, and verify that
its tree corresponds to the reviewed change; a `pull_request` row names its pull
request and no other row does.
The working-set step compares each live helper measurement with its row
exactly, so a change that moves a helper's fit, largest tile or tofu count fails
until the rows are re-recorded. The rows are bound to the runner image they were
recorded on (`RECORDING_IMAGES` in `sonicterm-text`'s `recording_image.rs`: image,
`ImageVersion` and `RUNNER_ARCH` per platform). A host is on that image when its
`ImageVersion` matches and its `RUNNER_ARCH` matches regardless of case; `ImageOS`
is not compared. There, and on every CI runner (`GITHUB_ACTIONS=true`), the
comparison is exact. On CI a difference fails the step with "re-record the helper
rows on <host image>" and names the recording image; identical rows on another
image pass and print the image mismatch as a note. Off CI, a host on another image
prints the differences as advisory. Completeness (`incomplete_glyphs` 0), no
unapproved raster failure and a live fit within `helper_bound`'s limit (the start at
scale 1, the maximum at scale 2) stay mandatory on every host. Re-recording also updates the recorded image. To re-record, let CI run on the head that
changes the working set, then copy every `glyph_atlas_working_set ...
source=helper` line (and, when the real renderer changed, every
`source=real_renderer` line) with its job id and log line into the table,
setting that source's run, attempt, commit, side and pull request together. The
step prints every row before it fails, once, naming every drift, so one run
yields a complete helper set. A real-renderer row is printed by a later step of
its job, which does not run once an earlier step of that job fails.

Insertion follows these rules:

1. a hit updates the entry’s last-used frame;
2. a rasterization miss stores a zero-area sentinel and is not retried every
   frame;
3. spaces use zero-area entries and need no upload;
4. normal, subpixel, and color tiles are copied into BGRA storage;
5. each write records a tight dirty rectangle;
6. when a tile does not fit, a growable atlas below 2048 doubles first; at
   2048 or at the entry cap, the coldest quarter is evicted deterministically
   and allocation retries.

Eviction is required for correctness as well as a memory bound: merely refusing
new entries would keep memory flat while later glyphs disappeared. Atlas resets
clear metadata and packing state in place without zeroing the 16 MiB CPU pixel
allocation. Atlas-local content identity changes on every reset or eviction.
Frame assembly and preedit caches qualify it with the device generation and the
renderer-owned allocation generation, so equal counters on replacement atlases
cannot validate old UVs. A changed stamp discards assembled glyphs before the
presenter and returns `AtlasRetry` without acknowledging the grid. Eviction
counts stay diagnostic counts, including their reset to zero; reset/replacement
logs do not describe an identity-only change as an eviction. Row-cache APIs
continue to use their existing `u64` content identity and are cleared on allocation
changes. The private `atlas_lifecycle.rs` module owns atlas resets, image promotion
and demotion, upload-mirror rebuilds, and retry settlement. Its device gates and
240-assembly image-idle policy are unchanged; a second, interval trigger
releases a promoted image atlas 30 s after renderable media was last visible,
without a frame (see Inline images). Both presenters borrow the same
`FrameBatches` slices for base quads, images, glyphs, overlay quads, and overlay
glyphs, preserving order without copying drawable data.

The CPU atlas contract distinguishes pixel meaning: monochrome and DirectWrite
subpixel tiles are linear coverage masks, while self-colored glyph pixels are
premultiplied sRGB-encoded BGRA8. Every write records a tight dirty rectangle as
`Coverage` or `Color`; a replacement in an evicted slot supersedes stale
intersecting records so the newest bytes cannot be interpreted with the prior
tile's kind. Each upload counts the drained rectangles before merging them
in place, first horizontally and then vertically, only within the same pixel
kind. A coverage rectangle one row tall or spanning complete atlas rows is uploaded
straight from the CPU atlas. Other coverage rectangles are packed row by row.
Both paths preserve the bytes. In color rectangles, staging copies opaque BGRA
pixels unchanged, zeros fully transparent pixels and converts only translucent
pixels so the sRGB view decodes them as premultiplied linear color. The CPU
bytes are never rewritten. On an Apple silicon Mac a render pass paints the merged
rectangles into the texture; other devices write them through the queue. The texture's
bytes are the same either way ([Rendering Modes](Rendering-Modes#vertex-and-atlas-uploads)).

One `Bgra8Unorm` glyph texture exposes both views without duplicating the pixel
payload. Its bind group pairs the unorm coverage view and sRGB color view with
nearest samplers. Ordinary glyphs, including subpixel-tagged instances, select
the coverage view; color-glyph instances select the color view. The instance
flags remain unchanged: `flags.x` selects self-colored glyphs and `flags.y`
preserves the DirectWrite subpixel marker. On Windows software presentation, the
full original CPU atlas remains live while its GPU texture is a 1×1 placeholder;
returning to GPU presentation rebuilds the matching texture, resets UV-bearing
caches, and forces a full redraw.

DirectWrite emits logical red, green, and blue ClearType coverage. SonicTerm
preserves those native coverage bytes without a hidden contrast curve; the
explicit `weight_scale` control is the only monochrome coverage adjustment.
Face selection happens first; regular, bold, italic, bold-italic, and monochrome
fallback glyphs then use the same adjustment. At fixed size and DPI, weight
changes preserve cell pitch, baseline, bitmap dimensions, bearings, and advances.
Different faces retain their natural ink shapes; color artwork is never reweighted.
The maximum channel is stored in alpha. The engine changes the byte layout from
RGBA to BGRA for the CPU atlas but does not perform a color-space conversion. With
`[font].subpixel_aa = "off"`, both presenters use the stored alpha maximum as one
grayscale coverage value. `rgb` maps the logical channels to matching display
channels; `bgr` reverses red and blue. The GPU path samples the unorm coverage
view and uses dual-source blending for independent destination-channel
attenuation. The Windows software path reads the original BGRA bytes and applies
the same operation in linear light. Color glyphs and inline images take
precedence over the subpixel marker and never enter this branch or the coverage
view. Both presenters instead convert their premultiplied encoded color texels
to premultiplied linear RGBA before nearest or bilinear sampling, composite in
linear light, and encode RGB once at output. The mode is presentation state, so
changing it invalidates the frame but keeps font stacks, raster tiles, and
atlases intact.

Software glyphs use one stabilized destination-pixel origin for one-to-one and
resampled axes. Nearest sampling stays inside the glyph tile; top/left clipping
advances past hidden source rows/columns. Sharp, rounded, and line quads all use
finite premultiplied linear RGBA (`0 ≤ RGB ≤ alpha ≤ 1`); opacity or mask
coverage scales RGB and alpha together.

The CPU compositor keeps its pixel loops, sampling, LCD blending, source-over lookup and
color encoder together in `software_frame.rs`. Clearing uses fixed-size pixel stores, and
the encoder searches its fixed threshold table locally rather than calling a shared slice
generic per channel. This keeps the hot operations in one codegen module when LTO is disabled.
`color` re-exports the shared blend and encoder, preserving one lookup-table owner. The
retained frame buffer and assembly scratch remain with their existing owners and are reused.

### Windows LCD subpixel policy

`[font].subpixel_aa` accepts `off`, `rgb`, and `bgr`; the default is `off`.
SonicTerm resolves a non-off request to LCD presentation only when all of these
conditions hold:

- the host is Windows;
- the configured backdrop selects an opaque hardware alpha mode;
- effective terminal background opacity is `1`;
- the final presenter is Windows CPU/GDI, or the wgpu device supports
  `DUAL_SOURCE_BLENDING`.

Mica, Acrylic, Tabbed, opacity below `1`, unsupported GPU devices, and
non-Windows hosts therefore use grayscale deterministically. A software-present
override does not make a configured transparent backdrop LCD-eligible merely
because the GDI swapchain itself is forced opaque.

On Windows, device creation requests `DUAL_SOURCE_BLENDING` only when the
adapter advertises it. No optional LCD feature is requested on other hosts. The
feature is negotiated when the shared device is created so `off` can change to
`rgb` or `bgr` live without recreating the device. The effective mode is part of
the retained frame key; changing the request invalidates and redraws the frame
without rebuilding fonts or either atlas.

For one subpixel sample, `coverage` is logical RGB coverage (or R/B-swapped for
`bgr`) and `foreground` is the transformed premultiplied linear foreground:

```text
weights.rgb = coverage.rgb * foreground.a
source.rgb = foreground.rgb * coverage.rgb
source.a = max(weights.r, weights.g, weights.b)
destination.rgb *= 1 - weights.rgb
destination.a *= 1 - source.a
```

The GPU pipeline emits source color and destination attenuation as the two blend
sources. Its non-LCD branches emit scalar alpha as the second source, preserving
ordinary source-over for monochrome text, color glyphs, images, and quads. The
Windows CPU presenter decodes the sRGB BGRA destination, applies the same
per-channel equation in linear light, then encodes RGB once. `off` uses the
subpixel tile's stored alpha maximum as grayscale coverage.

### Inline images

The pane worker decodes iTerm2, kitty and Sixel images outside the parser and
image-store locks. It reads kitty files on macOS and Linux and inflates direct
zlib data before pixel decoding. PNG dimensions come from the materialized
image, not its path or compressed stream. See [Terminal IO and VT](Terminal-IO-and-VT#kitty-graphics).
Encoded images whose declared width or height exceeds 8,192 pixels, or whose
pixel product exceeds 2,048², are rejected before decode. Accepted iTerm2/kitty
images are resized so the rendered width and height are each at most 1,024
pixels. Sixel decodes directly into a buffer with the same 1,024-pixel side
limit. The result is premultiplied sRGB-encoded BGRA8: RGB is encoded and already
multiplied by the linear alpha channel.

On Windows, image sequences first pass through ConPTY, which can drop Sixel and
kitty graphics before the app sees them; see
[Terminal IO and VT](Terminal-IO-and-VT#vt-parser-and-protocols).

Anchored kitty placements normalize the source rectangle against the transmitted
size, not the smaller retained bitmap. Each placement samples its own part of the
shared tile. Pane clipping narrows that range again. Empty crops emit nothing;
virtual placements keep their placeholder slices.

Decoded images remain owned by their pane. Count and byte retention are bounded
as described in [Memory](Memory). The renderer copies visible images into an
**independent** image atlas, so media pressure cannot evict text glyphs or reuse
text UVs. Image visibility is the intersection of its destination, its owning
pane's actual content rectangle after padding, and the surface. Image clipping
does not use the cell-layout minimum: a padding-exhausted pane has an empty image
clip, even if its grid still has one cell. The same visibility check controls
atlas residency and emission; fully clipped or undecoded images neither promote
the atlas nor allocate tiles. Clipping preserves original position and scale,
and carries visible destination/UVs separately from the original packed tile's
sample bounds. Both presenters interpolate at pixel centers, including fractional
native-size placement, and clamp taps to the original tile rather than the pane
cut. No cropped decoded-image copy is allocated; painter order and atlas limits
are unchanged.

GPU upload packing copies BGRA bytes unchanged at alpha 255 and writes
`[0, 0, 0, 0]` at alpha 0. For alpha 1–254, it unpremultiplies RGB in encoded
space, clamps it, decodes it through the sRGB transfer function, premultiplies
by alpha in linear light and re-encodes it for storage. Alpha and the CPU
source bytes never change. Windows software presentation converts each
selected texel with the same zero-alpha canonicalization and
unpremultiply/clamp/decode/repremultiply operation, then filters the resulting
premultiplied linear taps. The one GPU `Bgra8Unorm` texture is sampled through
its sRGB color view with linear filtering; hardware decoding likewise occurs
before bilinear filtering. Both presenters use the same texel-center convention
and clamp to the current image tile so adjacent packed tiles cannot bleed into
its edges. They composite in linear light and encode RGB once at output. The
atlas starts as
a 1×1 CPU/GPU placeholder, promotes to a 2048×2048 atlas only when renderable
media appears, and returns to the placeholder after 240 frames without renderable
media, or, without any frame, once no renderable media has been visible for 30 s
while the window is visible and idle. The release's debug line names its
`reason` (`idle_frames` or `idle_interval`), and the next frame with media
promotes the atlas again before drawing any image. A full image atlas skips older images rather than evicting text.
The atlas never evicts one image for another inside a frame, because an image already drawn could
lose its tile. When a visible image finds no room, the frame instead empties the image atlas and
packs the visible images again, once, newest first, so images you scrolled away from never keep the
visible ones blank. If the visible images alone do not fit, the older ones stay skipped, a warning
says how many, and the atlas is not packed again until the visible set or the media changes.

### Renderer construction

`GpuRenderer::new` remains synchronous; `new_with_shared_context` creates a
window-specific surface on the shared device without requesting another device.
An alternative staged path prepares an owned surface with `ContextRequest::startup`
on the window's event-loop thread, negotiates its adapter and device with
`ContextRequest::run` on a worker, and returns the context to the event-loop
thread for `GpuRenderer::finish_startup`. Finish reuses that surface and device;
configuration, pipelines, font stacks, and renderer ownership stay on the window
thread. Failed requests retain their surface, instance, and window for the
caller to release.

The Windows native font-weight test uses this staged path and keeps one request
in flight. Its held-request control requires a user event and a later native
redraw callback before allowing negotiation to proceed. Completion wakes the
event loop without polling redraws. The production App still uses the synchronous
constructors; staged negotiation does not move font setup or frame rendering
off the window thread.

### Retained pixels and damage

Both presenters bound frames to 16,384 pixels per side and 160 MiB of BGRA;
wgpu also applies `max_texture_dimension_2d`. Invalid initial geometry fails
construction. A rejected `try_resize` returns `false` and retains the usable
surface; `SoftwareFrame::new`/`prepare` reject invalid CPU frames before
allocation. A `GlyphInstance` stores an NDC rectangle, UVs, linear foreground
modulation, and color/subpixel/image-atlas flags.

Damage is a correctness boundary, not only an optimization. Every VT/grid
mutation must mark the affected rows in the same update.

Pointer pane focus, selection press, drag and release, wheel scrolling, scrollbar
drags and splitter drags add no window-wide grid dirt. Selection and focus are
window identity and the viewport is pane identity, so the frame plan repaints
them; the quad cache keys on selection overlap and row position, while the glyph
cache keys on content only. Pointer focus
and splitter drags complete their topology change with `TopologyDirt::ResizeOnly`:
a grid whose size changed is dirty on every row, a moved pane forces a full frame,
and an unchanged pane keeps its rows. Tab activation, reorder and transfer keep
window-wide dirt. A window focus change adds no grid dirt either.

```mermaid
flowchart TD
    change["visible state changed"] --> screen{"screen buffer"}
    screen -- primary --> rows["union dirty viewport rows"]
    screen -- alternate --> dirty{"any dirty row?"}
    dirty -- yes --> pane["complete surface-clipped pane"]
    dirty -- no --> none["no terminal damage"]
    rows --> union["union with UI and overlay damage"]
    pane --> union
    none --> union
    union --> retained["redraw retained frame inside damage scissor"]
    retained --> present["blit and present"]
```

A primary-screen pane can repaint the union of dirty viewport rows. Row bounds
use floor/ceil rules at fractional DPI so adjacent rows leave no seam, then
expand vertically by one native font-cell height so glyph bearings, positioned
marks, and compressed line spacing cannot leave ink outside the retained-frame
scissor. The expansion remains pane- and surface-clipped. If an alternate-screen
pane has any dirty row, the complete surface-clipped pane is damaged. This covers
TUI scrolling, insert/delete line, reverse index, erase, and other fixed-position
updates where a narrow row set can otherwise leave stale pixels.

The offscreen frame uses one attachment clear on first use or full-surface
replacement, without a second background reset draw. Partial damage loads the
retained frame, then replaces the damaged pixels with the premultiplied background
through a non-blending reset under the damage scissor. Reset and content share one
vertex buffer with separate draw ranges; ordinary content retains source-over
and LCD text retains dual-source blending. Transparent resets erase old ink
without accumulating alpha or changing pixels outside damage, and do not need a
later redraw to finish. After the reset, GPU content draws in this order:

```text
base quads -> inline images -> base glyphs -> overlay quads -> overlay glyphs
```

A scissor limits redraw to the damage rectangle. The renderer’s
`wgpu::util::TextureBlitter` copies the retained frame to the swapchain before
submit and present. The surface format is fixed to
`TextureFormat::Bgra8UnormSrgb`; colors are converted to linear values before
shader use so the sRGB target performs the only gamma encoding.

When the frame key changes, the planner classifies every changed field rather
than repainting the whole surface. `WindowIdentity::classify` and
`PaneIdentity::classify` destructure every field, so a new field does not
compile until it has a class.

| Class | Fields | Damage |
| --- | --- | --- |
| cursor | `cursor_visible`, `cursor_shape`, `cursor_blink_off`, `cursor_cell`, `cursor_glide` | the old and new drawn-cursor rows, ink-padded, plus the last presented cursor recolor bounds; while a glide is drawn, the previous and current sampled cursor positions each damage the ink-padded rows their cell box crosses (a sample between two rows damages both), at the pane's full width; the cursor class moves no content, so these are rows on the alternate screen too, while the grid rows a cursor move dirties still damage that whole pane |
| focus | `window_focused` | the cursor damage and the tab band |
| tab band | `tab_hash`, `hover_tab`, `close_icon` (the hovered tab's close icon at rest, under the pointer or held), `close_override`, `process_privileged` | the tab band, padded upward by one native font-cell height, plus the last presented and the current tab-title glyph ink; nothing while the bar is hidden |
| selection | `selection` | the active pane's rows whose selection quads differ |
| scrollbar | a pane's `scrollbar_bucket` alone | the drawn scrollbar track, from the geometry the draw uses |
| scroll | a pane's `scrollback_len`, `scrollback_evicted` and `view_top_abs`, when history only advanced, or was trimmed or cleared, and the view follows live output before and after | that pane's rectangle, plus everything its rows drew in the last presented frame and draw in this one, which can overhang it |
| preedit | `ime_hash`, `overlay_active` and `preedit`, when text composed at the cursor is the only overlay before and after; only on the Windows CPU presenter, and full on every other path | everything drawn for that text in the last presented frame and in this one (background, glyphs and the cursor inside it), plus the cursor's cell |
| full | every other field, except the dirt and hover fields below | the whole surface |

A scroll stays a scroll only when nothing drawn over the rows or anchored to them
exists. An active overlay, a selection, copy mode, a hovered link, a scrolled-back
active view, inline images in the scrolled pane, the degraded wgpu path, a missing ink
record of that pane, or any full-class change in the same frame makes it full. So
does a frame in which every drawn pane scrolled, since no still pane's pixels are
left to keep; a window with one pane therefore repaints whole when it scrolls. A
still pane that shows the cursor assembles the cursor's row as well.

A pane's `revision` and `dirty_generation` are dirt fields, not a class: they are
damaged through the ink-padded strips of the slots that draw the dirty live rows.
`hovered_url_cells` keeps its own narrow path, the old and new hovered rows.

The command badge's hash covers the status kind and the drawn badge, so a running
tab does not repaint the band every second, but a change of kind, such as Idle to
Running before any badge is drawn, repaints it once. A block cursor recolors only the part of
each text glyph inside its cell's columns, cutting a glyph that crosses the cell's left or right
edge, at the glyph's full height, and a color glyph whole; either can be taller than the cursor
row plus its pad, so
after assembly the damage also covers the recolored glyphs: both the previous and the
current bounds whenever the recolor changed, and the current bounds when only the
cursor or focus class is set. Recolor bounds that are not finite add the active
pane, and tab-title ink that is not finite adds the surface. The cursor-shape,
cursor-blink, blink-phase and focus setters keep the frame key, so these changes
reach the planner as classes rather than as a first frame. The app samples the
blink phase once per frame and hands it to the renderer; an off phase hides only
the terminal cursor's pixels, while `cursor_cell`, the IME anchor and copy
mode's cursor are unchanged.

Some changes stay whole-surface or whole-pane:

- while an overlay is active in the old or new key, any key change damages the
  whole surface, because overlays draw over everything and where they drew is not
  known; only the Windows CPU presenter bounds an IME preedit that is the only
  overlay, by what was drawn for it before and now;
- a class change on an alternate-screen pane damages that whole pane, except a cursor or
  focus change, which moves no content and damages only the cursor's rows as on the
  primary screen. A cursor move also dirties its old and new grid rows, and any dirty
  row damages the whole alternate-screen pane, so the frame of the move does; the glide
  frames that follow it do not;
- a cursor and a scrollbar are laid out in a box of at least one cell inside the pane's
  padding. While that box reaches past the rectangle of any pane on screen, as in a split
  squeezed below one cell or one with negative padding, every change repaints the whole surface;
- degraded plans keep whole-surface damage, except that Windows GDI assembles and
  rewrites only the changed area for
  [edited rows, a scrolled pane and the cursor](Rendering-Modes#windows-cpu-presentation).
  The first frame always paints the whole surface.

Classes changed in one frame union into the single damage rectangle, so a tab-band
and a cursor change also repaint everything between them. The
`damage_waste_permille_sum` counter ([Logging](Logging#renderer-fields))
measures the area that rectangle covers beyond its parts. A changed key with no
dirty live row and empty damage, such as a revision bump from `set_autowrap`,
plans `Noop` and acknowledges nothing. `Noop` also covers an unchanged key and a
change whose only dirt is scrolled out of view; every other frame is `Partial`
or `Full`.

Narrow damage is correct because every primitive that meets the damage is
assembled and drawn in order under the scissor. A `Full` frame assembles every
row. A `Partial` frame assembles every dirty slot, every row whose ink-padded
strip meets the damage, and every row whose valid ink record meets the damage,
the drawn cursor cell or the last presented cursor-recolor bounds, and every row
of a pane that scrolled, since each of its slots shows another row; a row it does
not emit keeps its retained pixels and its record. Everything that is not a terminal row (pane
chrome, cursor, selection, highlights, inline images, scrollbars, tab bar and
overlays) is assembled whole and clipped by the scissor.

A row's ink record is the outward-rounded union of what it presented: its
glyphs, tofu, background and underline quads, unclipped to the pane, so a
neighbouring pane's overhanging glyph or a tall glyph rows away is found. It is
staged during assembly and committed only when the frame presents, and it is
trusted only while the slot still shows the same absolute row with the same
content stamp; a clean visible row with no valid record makes the frame `Full`,
except in a scrolled pane, whose rows are all assembled. A changed row's glyphs can
overhang its pane, so the damage also covers what each changed
row last presented. After assembly the new ink of changed rows, the recolor and the tab-title widening can still grow the damage; if
the final damage reaches the record of a row the frame did not assemble, the
frame is assembled again as `Full` in the same render call and counted once in
`partial_fallbacks`. On the hardware path that frame repaints the whole surface, as
does one whose changed row has no committed record: what it drew before is then
unknown. The Windows CPU presenter still rewrites only the area it can prove.

A presented `Partial` frame acknowledges, per pane, only the dirty live rows
whose slot it assembled; a `Full` frame, and either frame for a scrolled pane,
acknowledges every row. A dirty live row
below a scrolled-back view has no slot, so it keeps its dirt bit until a frame
draws it.

### Presentation outcomes

`GpuRenderer::render_with_outcome` reports every frame as a `PresentOutcome`.
`present.rs` hands the frame's layers to exactly one presenter: GDI when
software-render degradation is enabled on Windows, otherwise the wgpu swapchain
presenter. The render body has no presenter `cfg` branches.

```mermaid
flowchart TD
    start["render_with_outcome"] --> panes{"any panes?"}
    panes -->|no| noPanes["Skipped(NoPanes)"]
    panes -->|yes| gate{"device accepts work?"}
    gate -->|no| unavailable["RenderingUnavailable"]
    gate -->|yes| plan{"frame plan"}
    plan -->|same key| unchangedPlan{"retained GDI frame?"}
    unchangedPlan -->|yes| reblitGate{"device accepts the cached present?"}
    reblitGate -->|yes| reblit["CachedReblit"]
    reblitGate -->|no| unavailable
    unchangedPlan -->|no| skipUnchanged["Skipped(Unchanged)"]
    plan -->|no pixel to assemble| skipNoop["Skipped(Noop)"]
    plan -->|draw| evicted{"atlas identity changed during assembly?"}
    evicted -->|yes| atlasRetry["AtlasRetry"]
    evicted -->|no| presenter{"presenter"}
    presenter -->|software on Windows| gdi["compose CPU frame, GDI blit"]
    presenter -->|otherwise| acquire{"swapchain texture?"}
    acquire -->|no texture| recovered{"device accepts work after recovery?"}
    recovered -->|yes| surfaceRetry["SurfaceRetry(reason)"]
    recovered -->|no| unavailable
    acquire -->|texture| wgpuPresent["draw, submit, present"]
    gdi --> kept{"device accepted the frame?"}
    wgpuPresent --> kept
    kept -->|yes| presented["Presented"]
    kept -->|no| unavailable
```

| Outcome | When | `render` result |
| --- | --- | --- |
| `Skipped(NoPanes)` | The caller supplied no pane. | `Ok(())` |
| `Skipped(Unchanged)` | The frame plan matches the retained frame key. | `Ok(())` |
| `Skipped(Noop)` | Software rendering found no pixel that needs new assembly. | `Ok(())` |
| `CachedReblit` | The plan is unchanged, and the GDI presenter reblitted its retained CPU frame with the device accepting work before and after the blit. | `Ok(())` |
| `AtlasRetry` | The qualified glyph-atlas identity changed during assembly; stale UVs were discarded and one retry requested. | `Ok(())` |
| `SurfaceRetry(reason)` | The surface timed out, was occluded, outdated, suboptimal, or lost while the device still accepted work. | `Ok(())` |
| `RenderingUnavailable` | The device stopped accepting work; the outcome carries its generation, gate reading, and whether it reports the stop. | `Err` only when it reports the stop |
| `Presented` | The frame passed the presentation boundary and its plan was acknowledged. | `Ok(())` |
| `Failed(error)` | A fallible step failed, such as software-frame allocation, the GDI blit, or surface recreation. | `Err(error)` |

Only `Presented` advances `successful_frame_count` and acknowledges the plan;
every other outcome keeps its dirty rows. A cached reblit still increments
`present_call_count`, but never acknowledges a new plan. Its device checks run
before and after GDI; a stopped reblit returns before any focus-flash redraw.
For wgpu, `Presented` means submission/present invocation passed the device
checks, not proof of later physical scanout. Surface loss is not device loss: once
the device has stopped, a surface result is reported as `RenderingUnavailable`.
A reconfigured or recreated surface on a stopped device reports the stop at once
and requests no redraw; a timed-out or occluded surface still requests the next
redraw and leaves the one-time stop report to that frame's device check. After a
typed surface retry on a usable device, Timeout is app-paced and Occluded suppresses
frames with the macOS-only slow probe described in [Rendering Modes](Rendering-Modes).
Other surface reasons keep the renderer's native request. The Result adapter restores
native retry only for Timeout/Occluded, without double-requesting other reasons.

`GpuRenderer::render` keeps its `Result<()>` signature: it runs
`render_with_outcome` and maps the outcome through
`PresentOutcome::into_render_result`. The main-window and child-window redraw
paths call `render_with_outcome` and apply the same mapping, so their logging and
runtime smoke checks see the results that `render` returns.

### Custom terminal glyphs

Box drawing, block elements, Powerline, Braille, sextants, octants, progress
symbols, and related characters can bypass font fallback. `BlockKey::from_char`
selects geometry and `block_sprite_with_cell_metrics` rasterizes it with
tiny-skia. A reserved font slot prevents collisions with native font glyphs.
The adapted WezTerm implementation is attributed in
`crates/sonicterm-block-glyph/LICENSE-WEZTERM`.

### Code locations

| Topic | Primary paths |
| --- | --- |
| Render boundary | `crates/sonicterm-render-model/src/{pane_render,inputs,geometry}.rs` |
| Renderer font adapter | `crates/sonicterm-engine/src/fontstack.rs` |
| Discovery and matching | `crates/sonicterm-font/src/db.rs`, `crates/sonicterm-font/src/locator/` |
| HarfBuzz shaping | `crates/sonicterm-font/src/shaper/harfbuzz.rs` |
| Shared colour and `hvgl` font buffers | `crates/sonicterm-font/src/font_bytes.rs` |
| Rasterization and native wrappers | `crates/sonicterm-font/src/rasterizer/`, `crates/sonicterm-font/src/{ftwrap,hbwrap,fcwrap}.rs` |
| CPU atlas and row cache | `crates/sonicterm-text/src/{glyph_atlas,row_glyph_cache,shape}.rs` |
| Atlas upload and image atlas | `crates/sonicterm-gpu/src/{core,atlas_upload,mapped_upload}.rs` |
| Presentation seam and outcomes | `crates/sonicterm-gpu/src/{present,core}.rs` |
| Custom glyphs | `crates/sonicterm-block-glyph/src/` |
| Inline-image decode and retention | `crates/sonicterm-app/src/app/media.rs` |
