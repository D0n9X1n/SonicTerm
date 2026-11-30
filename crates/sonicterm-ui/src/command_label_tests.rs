use super::*;
use crate::command_palette::all_actions;
use std::collections::BTreeSet;

/// Variant identifiers are unique and cover every canonical representative action.
#[test]
fn variant_kinds_are_unique_and_exhaustive() {
    let declared: BTreeSet<&str> = ALL_VARIANT_KINDS.iter().copied().collect();
    assert_eq!(declared.len(), ALL_VARIANT_KINDS.len());
    let represented: BTreeSet<&str> = all_actions().iter().map(variant_kind).collect();
    assert_eq!(represented, declared);
}

/// Metadata retains existing action identities, parameter-independent keys, and search aliases.
#[test]
fn command_descriptors_preserve_existing_identity_and_aliases() {
    for action in all_actions() {
        let entry = descriptor(&action);
        assert_eq!(entry.id, variant_kind(&action));
        assert!(ALL_VARIANT_KINDS.contains(&entry.id));
        assert_eq!(entry.aliases, keywords(&action));
        assert!(entry.label_key.starts_with("command-"));
    }
    assert_eq!(descriptor(&Action::ActivateTab(0)), descriptor(&Action::ActivateTab(19)));
    assert_eq!(
        descriptor(&Action::ApplyTheme("one".into())),
        descriptor(&Action::ApplyTheme("two".into()))
    );
    assert_eq!(
        descriptor(&Action::CloseActivePaneOrTab).aliases,
        &["close", "quit", "x", "pane", "tab", "cmd+w"]
    );
    assert_eq!(
        descriptor(&Action::QuitApp).aliases,
        &["quit", "exit", "close app", "cmd+q", "terminate"]
    );
}

/// Requirements use the attached window's facts without granting actions outside the READONLY whitelist.
#[test]
fn command_context_requirements_and_readonly_policy_are_explicit() {
    let mut context = CommandContext::default();
    assert_eq!(disabled_reason(&Action::NewTab, &context), Some(DisabledReason::NoWindow));
    assert_eq!(disabled_reason(&Action::NewWindow, &context), None);
    context.window_available = true;
    assert_eq!(disabled_reason(&Action::CloseTab, &context), Some(DisabledReason::NoTab));
    context.tab_count = 2;
    assert_eq!(disabled_reason(&Action::SplitRight, &context), Some(DisabledReason::NoPane));
    context.pane_available = true;
    assert_eq!(
        disabled_reason(&Action::CopyToClipboard, &context),
        Some(DisabledReason::NoSelection)
    );
    context.selection_available = true;
    assert_eq!(disabled_reason(&Action::CopyToClipboard, &context), None);
    assert_eq!(disabled_reason(&Action::ActivateTab(1), &context), None);
    assert_eq!(
        disabled_reason(&Action::ActivateTab(2), &context),
        Some(DisabledReason::MissingTab)
    );
    for (index, direction) in
        [Direction::Left, Direction::Right, Direction::Up, Direction::Down].into_iter().enumerate()
    {
        assert_eq!(
            disabled_reason(&Action::FocusPane(direction), &context),
            Some(DisabledReason::NoNeighbor)
        );
        context.focus_available[index] = true;
        assert_eq!(disabled_reason(&Action::FocusPane(direction), &context), None);
    }
    context.read_only = true;
    for action in all_actions() {
        let expected = matches!(
            action,
            Action::NextTab
                | Action::PrevTab
                | Action::ActivateTab(_)
                | Action::ActivateLastTab
                | Action::FocusPane(_)
                | Action::OpenSearch
                | Action::CheckForUpdates
                | Action::SaveCurrentSettings
                | Action::ShowMemoryUsage
                | Action::CopyMemoryReport
                | Action::ShowAbout
                | Action::ShowAgents
                | Action::SetDefaultHandlers
                | Action::OpenCommandPalette
                | Action::RenameWindow
                | Action::ChooseStatusLineSegments
                | Action::ChooseFontFamily
                | Action::ChooseTheme
                | Action::FocusStatusLine
                | Action::FocusNextNeedsYou
        );
        assert_eq!(descriptor(&action).read_only_allowed, expected, "{action:?}");
        assert_eq!(
            disabled_reason(&action, &context),
            (!expected).then_some(DisabledReason::ReadOnly),
            "{action:?}"
        );
    }
}

/// Every action has a visible label and a haystack containing that label and its aliases.
#[test]
fn labels_and_keywords_feed_one_search_haystack() {
    for action in all_actions() {
        let label = label(&action);
        let haystack = search_haystack(&action);
        assert!(!label.is_empty(), "{action:?} has no display label");
        assert!(haystack.starts_with(&label), "{action:?} haystack lost its label");
        for keyword in keywords(&action) {
            assert!(haystack.contains(keyword), "{action:?} haystack lost keyword {keyword:?}");
        }
    }
}

/// Parameterized actions keep their values in human-readable labels.
#[test]
fn parameterized_labels_preserve_action_values() {
    assert_eq!(label(&Action::ActivateTab(2)), "Activate Tab 3");
    assert_eq!(
        label(&Action::ResizePane { dir: Direction::Left, amount: 7 }),
        "Resize Pane Left by 7"
    );
    assert_eq!(label(&Action::ApplyTheme("gruvbox".into())), "Apply Theme: gruvbox");
}

/// `focus_status_line` is a window command labelled "Focus Status Line" in the palette, and READONLY
/// allows it because it only moves keyboard focus.
#[test]
fn focus_status_line_is_a_read_only_window_command() {
    let entry = descriptor(&Action::FocusStatusLine);
    assert_eq!(entry.id, "FocusStatusLine");
    assert_eq!(entry.label_key, "command-focus-status-line");
    assert!(entry.read_only_allowed);
    assert_eq!(entry.requirement, CommandRequirement::Window);
    assert!(all_actions().contains(&Action::FocusStatusLine));
    assert_eq!(crate::i18n::test_translator("en").translate(entry.label_key), "Focus Status Line");
}

/// `focus_next_needs_you` is a window command labelled "Go to Next Agent Needing You" in the
/// palette, in every translation, and READONLY allows it because it only moves focus.
#[test]
fn focus_next_needs_you_is_a_read_only_window_command() {
    let entry = descriptor(&Action::FocusNextNeedsYou);
    assert_eq!(entry.id, "FocusNextNeedsYou");
    assert_eq!(entry.label_key, "command-focus-next-needs-you");
    assert!(entry.read_only_allowed);
    assert_eq!(entry.requirement, CommandRequirement::Window);
    assert!(all_actions().contains(&Action::FocusNextNeedsYou));
    for (locale, label) in [
        ("en", "Go to Next Agent Needing You"),
        ("zh-CN", "转到下一个需要你的代理"),
        ("ja", "対応が必要な次のエージェントへ移動"),
    ] {
        assert_eq!(crate::i18n::test_translator(locale).translate(entry.label_key), label);
    }
}

/// `show_agents` is a window command labelled "Agents…" that READONLY allows, because the page only
/// lists agents and disconnecting one writes nothing to a pane; the palette lists it.
#[test]
fn show_agents_is_a_read_only_window_command() {
    let entry = descriptor(&Action::ShowAgents);
    assert_eq!(entry.id, "ShowAgents");
    assert_eq!(entry.label_key, "command-show-agents");
    assert!(entry.read_only_allowed);
    assert_eq!(entry.requirement, CommandRequirement::Window);
    assert!(crate::command_palette::palette_actions().contains(&Action::ShowAgents));
    assert_eq!(label(&Action::ShowAgents), "Agents…");
    assert_eq!(crate::i18n::test_translator("en").translate(entry.label_key), "Agents…");
}

/// `run_in_new_tab` is a window command labelled "Run: <title>" (or the program name) in every
/// translation, refused in READONLY because it creates a pane.
#[test]
fn run_in_new_tab_is_labelled_by_its_title_and_refused_in_readonly() {
    let run = |argv: &[&str], title: Option<&str>| {
        Action::RunInNewTab(sonicterm_types::RunInNewTab {
            argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
            cwd: sonicterm_types::RunCwd::Current,
            title: title.map(str::to_owned),
        })
    };
    let titled = run(&["/usr/bin/top"], Some("Watch"));
    let entry = descriptor(&titled);
    assert_eq!(entry.id, "RunInNewTab");
    assert_eq!(entry.label_key, "command-run-in-new-tab");
    assert!(!entry.read_only_allowed);
    assert_eq!(entry.requirement, CommandRequirement::Window);
    for (locale, said) in [("en", "Run: Watch"), ("zh-CN", "运行：Watch"), ("ja", "実行：Watch")]
    {
        assert_eq!(localized_label(&titled, &crate::i18n::test_translator(locale)), said);
    }
    let bare = run(&["/usr/bin/top", "-o"], None);
    assert_eq!(localized_label(&bare, &crate::i18n::test_translator("en")), "Run: top");
    assert_eq!(label(&bare), "Run: top");
}
