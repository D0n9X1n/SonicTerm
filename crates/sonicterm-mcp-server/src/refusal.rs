//! Why a control tool was refused: one stable code and one sentence per reason.

use crate::LoopReply;

/// Why a control tool was refused, with its stable code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `[mcp] control = "off"`.
    ControlOff,
    /// The pane is not the agent's and `control = "agent"`.
    OutOfScope,
    /// The pane's window is in READONLY.
    ReadOnly,
    /// No live pane has that id.
    PaneGone,
    /// The pane's input queue is full or holds queued input.
    InputBusy,
    /// Under `isolation = "session"`, another agent session created the pane.
    OtherSession,
    /// Another agent run owns the pane, or its command is still running.
    Busy,
    /// The pane's parser stayed busy past the bounded wait; retrying soon may succeed.
    ParserBusy,
    /// The pane shows no shell integration (no OSC 133 B).
    NoShellIntegration,
    /// Something is typed at the prompt, or typing arrived while the previous command ran.
    DraftPresent,
    /// The window could not host a new pane.
    Unavailable,
    /// The pane is the main window's last tab.
    LastTab,
    /// The pane's tab is zoomed on a different pane, so selecting it would change the user's zoom.
    Zoomed,
    /// The session put a message in front of the user less than two seconds ago.
    RateLimited,
}

impl Refusal {
    /// The code a tool error carries.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::ControlOff => "control_off",
            Self::OutOfScope | Self::OtherSession => "out_of_scope",
            Self::ReadOnly => "readonly",
            Self::PaneGone => "pane_gone",
            Self::InputBusy => "input_busy",
            Self::Busy => "busy",
            Self::ParserBusy => "parser_busy",
            Self::NoShellIntegration => "no_shell_integration",
            Self::DraftPresent => "draft_present",
            Self::Unavailable => "unavailable",
            Self::LastTab => "last_tab",
            Self::Zoomed => "zoomed",
            Self::RateLimited => "rate_limited",
        }
    }

    /// A one-line explanation for the agent.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::ControlOff => "control tools are off ([mcp] control = \"off\")",
            Self::OutOfScope => "the pane was not created by an agent; [mcp] control = \"agent\"",
            Self::OtherSession => {
                "another agent session created the pane; [mcp] isolation = \"session\""
            }
            Self::ReadOnly => "the pane's window is in READONLY",
            Self::PaneGone => "no pane has that id",
            Self::InputBusy => "the pane's input queue is busy",
            Self::Busy => "an agent run owns the pane or its command is still running",
            Self::ParserBusy => "the pane's parser stayed busy; try again",
            Self::NoShellIntegration => "the pane shows no shell prompt marks (OSC 133)",
            Self::DraftPresent => {
                "text is typed at the prompt, or typing arrived during the last command"
            }
            Self::Unavailable => "the window cannot host a new pane now",
            Self::LastTab => "the pane is the main window's last tab",
            Self::Zoomed => "the pane's tab is zoomed on another pane",
            Self::RateLimited => "at most one focus_pane or notify per session every 2 s",
        }
    }

    /// This refusal as the loop's reply.
    pub fn reply(self) -> LoopReply {
        LoopReply::Refused(self.code(), self.message().to_owned())
    }
}

/// The C1 range and every C0 control: a `run_command` command must contain none.
pub fn has_control_character(command: &str) -> bool {
    command.chars().any(|character| character.is_control())
}
