//! `run_action` on the event loop: scroll the pane that is active in its window.

use sonicterm_cfg::keymap::{Action, ScrollAction};
use sonicterm_mcp_server::agents::Access;
use sonicterm_mcp_server::{LoopReply, Refusal};

use crate::app::App;

pub(super) fn run(app: &mut App, access: Access, pane_id: u64, action: ScrollAction) -> LoopReply {
    if let Err(reason) = app.authorize_control(access, pane_id, false) {
        // When: authorize_control refuses the pane, do not reveal its active state.
        return reason.reply();
    }
    let Some(slot) = app.registry.locate_pane(pane_id) else {
        // When: locate_pane cannot resolve a live leaf, no cached focus can substitute for it.
        return Refusal::PaneGone.reply();
    };
    let window = &app.registry.windows[&slot.window_id];
    if window.role.is_report() {
        // When: the window role is a report, its navigation is not agent input.
        return Refusal::PaneGone.reply();
    }
    if window.tabs.active_index() != slot.tab_index
        || window.tab_states[slot.tab_index].active_pane != pane_id
    {
        // When: the active tab or active_pane differs, explicit source dispatch would scroll a different terminal.
        return LoopReply::Refused("not_active", "use focus_pane first".into());
    }
    if !app.run_action_for_window(&Action::Scroll(action), slot.window_id) {
        // When: run_action_for_window cannot handle the source window, no scroll was applied.
        return Refusal::Unavailable.reply();
    }
    LoopReply::ActionRan
}

#[cfg(test)]
#[path = "actions_tests.rs"]
mod actions_tests;
