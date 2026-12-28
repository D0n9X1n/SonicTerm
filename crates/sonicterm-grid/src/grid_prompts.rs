//! OSC 133 prompt regions, stable row tokens, and the pinned command run an agent waits on.
//!
//! A region opens at A and records B (where input begins), C (where output begins) and D (the
//! command's end and exit code). Regions live in a bounded deque that moves with the
//! alternate-screen swap; their `seq` counter and the one pinned run live on the outer grid, so a
//! waiter keeps its identity across eviction and screen changes.

use std::time::Instant;

use super::*;

/// A stable name for a row: survives scrolling, a full history and history clears.
///
/// `line` is the row's position in the screen's lifetime count of rows,
/// `lines_scrolled() - scrollback_len() + absolute_row`. Each screen keeps its own count and
/// an alternate screen starts past every earlier one, so tokens never collide across screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RowToken {
    /// The row's lifetime line number on its screen.
    pub line: u64,
    /// Whether the row belongs to the alternate screen.
    pub alt: bool,
}

/// Which value a shell integration says its D's exit code came from (the `sonicterm_src=` key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitSource {
    /// A native program's exit status (PowerShell's `$LASTEXITCODE`).
    Native,
    /// PowerShell's own failure, reported as 1.
    PowerShell,
    /// The POSIX shell's `$?`, or PowerShell's success.
    Status,
}

impl ExitSource {
    /// The source a `sonicterm_src=` value names; `None` for a value this build does not know.
    pub fn from_param(value: &[u8]) -> Option<Self> {
        match value {
            b"native" => Some(Self::Native),
            b"powershell" => Some(Self::PowerShell),
            b"status" => Some(Self::Status),
            _ => None,
        }
    }

    /// The name `run_command` reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::PowerShell => "powershell",
            Self::Status => "status",
        }
    }
}

/// The run an agent is waiting on, recorded independently of the evictable region deque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedRun {
    /// The `seq` of the region the command was typed at.
    pub seq: u64,
    /// The screen the run was pinned on; marks on the other screen never touch it.
    pub alt: bool,
    /// Whether C arrived for the region.
    pub output_seen: bool,
    /// Where the command's output begins.
    pub output_start: Option<RowToken>,
    /// The column on `output_start`'s row where C arrived; the prompt and command are before it.
    pub output_start_col: u16,
    /// When C arrived; typing admitted before it may have reached the command line.
    pub output_at: Option<Instant>,
    /// Where the command ended.
    pub end: Option<RowToken>,
    /// The column on `end`'s row where D arrived.
    pub end_col: u16,
    /// `Some(exit_code)` once D arrived for the region.
    pub exit: Option<Option<i32>>,
    /// A newer prompt opened before the run finished, so its completion can no longer arrive.
    pub evicted: bool,
    /// A prompt opened on the run's screen after its D. The command's own output can print D, so
    /// only a later prompt says the shell took control back; a forged D alone never ends a run.
    pub prompt_after_end: bool,
    /// The run's C came from an authenticated shell marker (one carrying the pane's token).
    pub output_authenticated: bool,
    /// The run's latest D came from an authenticated shell marker.
    pub end_authenticated: bool,
    /// Where the latest D says its code came from; `None` when it named no known source.
    pub exit_source: Option<ExitSource>,
}

/// A completed command's output span, for reading what the last command printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpan {
    /// The region's identity.
    pub seq: u64,
    /// Absolute row where output began; `None` once it left history.
    pub output_start_row: Option<u64>,
    /// The column on `output_start_row` where C arrived; it equals the width past a full row.
    pub output_start_col: u16,
    /// Absolute row where the command ended; `None` once it left history.
    pub end_row: Option<u64>,
    /// The column on `end_row` where D arrived; output on that row ends before it.
    pub end_col: u16,
    /// The exit code D reported.
    pub exit_code: Option<i32>,
    /// The output's first row already left history, so the span is incomplete.
    pub output_truncated: bool,
}

/// Where a finished command's input and output sit, for listing recent commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandRegion {
    /// The region's identity.
    pub seq: u64,
    /// Absolute row and column where the typed command begins (B); `None` without a B or once its
    /// row left history.
    pub input_start: Option<(u64, u16)>,
    /// Absolute row where the command's output begins (C); `None` once it left history.
    pub output_start_row: Option<u64>,
    /// The column on `output_start_row` where C arrived.
    pub output_start_col: u16,
    /// When C was parsed.
    pub output_start_at: Option<Instant>,
    /// Absolute row where the latest D arrived; `None` once it left history.
    pub end_row: Option<u64>,
    /// The column on `end_row` where the latest D arrived.
    pub end_col: u16,
    /// When the latest D was parsed.
    pub end_at: Option<Instant>,
    /// The exit code the latest D reported.
    pub exit_code: Option<i32>,
    /// The latest D carried the pane's shell token.
    pub end_authenticated: bool,
}

impl Grid {
    /// Record an OSC 133 `A` (prompt-start) marker at the cursor row.
    /// Coalesces consecutive markers on the same row so a shell that emits
    /// the marker more than once per prompt doesn't bloat the buffer.
    pub fn record_prompt_start(&mut self) {
        let row = self.cursor_absolute_row();
        if matches!(self.prompts.back(), Some(prompt) if prompt.start_row == Some(row) && !prompt.output_seen && !prompt.completed && !prompt.input_proof_lost)
        {
            // When: `matches!` finds a prompt at `row` whose command has not started, coalesce
            // the marker; once C was seen, an A on the same row is a new prompt.
            return;
        }
        let is_alt = self.is_alt();
        // On the pinned screen, a newer prompt after D closes the run; before D, it means the run's
        // completion can no longer arrive. Both are decided before the deque changes.
        if let Some(run) = self.pinned_run.as_mut().filter(|run| run.alt == is_alt) {
            if run.exit.is_some() {
                run.prompt_after_end = true;
            } else {
                // When: the pinned run has no `exit` yet, a newer prompt means its D cannot arrive.
                run.evicted = true;
            }
        }
        // A prompt after D says the shell took control back, so the previous command is finished;
        // a later D lands on the new region and never reopens it.
        if let Some(previous) = self.prompts.back_mut().filter(|previous| previous.completed) {
            previous.settled = true;
        }
        if self.prompts.len() >= PROMPT_REGION_LIMIT {
            self.prompts.pop_front();
        }
        let seq = self.prompt_seq_next;
        self.prompt_seq_next = self.prompt_seq_next.saturating_add(1);
        self.prompts.push_back(PromptRegion {
            seq,
            start_row: Some(row),
            input_start: None,
            input_start_at: None,
            input_proof_lost: false,
            output_start_row: None,
            output_start_col: 0,
            output_start_at: None,
            output_seen: false,
            end_row: None,
            end_col: 0,
            completed: false,
            exit_code: None,
            end_at: None,
            end_authenticated: false,
            settled: false,
        });
    }

    /// Record an OSC 133 `B` (input-start) marker at the cursor in the newest region; a duplicate
    /// cannot replace the first position, even when that row has left history.
    pub fn record_input_start(&mut self) {
        let at = (self.cursor_absolute_row(), self.cursor.col.min(self.cols.saturating_sub(1)));
        if let Some(last) = self.prompts.back_mut().filter(|last| last.input_start_at.is_none()) {
            last.input_start = Some(at);
            last.input_start_at = Some(Instant::now());
        }
    }

    /// In-place scrolling does not rebase absolute marks. Invalidate only the newest pre-C
    /// proof when the moved rows include A or the input span from B down. While the prompt
    /// is still being drawn, the first B will establish input at its post-scroll position.
    pub(super) fn invalidate_input_on_row_move(&mut self, top: usize, bottom: usize) {
        let history = self.scrollback.len() as u64;
        let moved = history + top as u64..=history + bottom as u64;
        if let Some(prompt) = self
            .prompts
            .back_mut()
            .filter(|prompt| !prompt.output_seen && prompt.input_start_at.is_some())
        {
            prompt.input_proof_lost |= prompt.start_row.is_some_and(|row| moved.contains(&row))
                || prompt.input_start.is_some_and(|(row, _)| row <= *moved.end());
        }
    }

    /// The newest prompt while a command can still be typed at it and its marks locate the input.
    fn intact_input(&mut self) -> Option<&mut PromptRegion> {
        self.prompts.back_mut().filter(|prompt| !prompt.output_seen && !prompt.input_proof_lost)
    }

    /// Whether any row from `first` on has a character at or right of column `from(row)`.
    fn has_text(&self, first: u64, from: impl Fn(u64) -> usize) -> bool {
        let end = self.scrollback.len() as u64 + self.visible.len() as u64;
        (first..end).any(|abs| {
            self.row_at_abs(abs).is_none_or(|row| {
                row.get_range(from(abs), row.len()).any(|cell| cell.ch != ' ' && cell.ch != '\0')
            })
        })
    }

    /// Give up the proof of a blank input line before every row is cut at `cols`, if the mark or a
    /// character of a draft is cut with it. Blank columns alone prove nothing afterwards.
    pub(super) fn lose_input_right_of(&mut self, cols: u16) {
        let input = self.intact_input().and_then(|prompt| prompt.input_start);
        let Some((input_row, input_col)) = input.filter(|_| cols < self.cols) else {
            // When: there is no `input` to cut or `cols` cuts nothing, the proof stands.
            return;
        };
        let edge = usize::from(cols) - 1;
        let clipped = |abs| {
            // A wide character that starts in the last column is cut too.
            let split = self
                .row_at_abs(abs)
                .and_then(|row| row.get(edge))
                .is_some_and(|cell| cell.flags.contains(CellFlags::WIDE));
            draft_start(abs, input_row, input_col).max(edge + usize::from(!split))
        };
        let lost = input_col >= cols || self.has_text(input_row, clipped);
        if let Some(prompt) = self.intact_input() {
            prompt.input_proof_lost = lost;
        }
    }

    /// Forget every mark on rows from absolute row `bottom` on, which are about to be cut off, and give
    /// up the proof of a blank input line if it needs one of those rows.
    pub(super) fn cut_marks_below(&mut self, bottom: u64) {
        let draft = self.has_text(bottom, |_| 0);
        if let Some(prompt) = self.intact_input() {
            let below = |row: u64| row >= bottom;
            prompt.input_proof_lost = prompt.start_row.is_some_and(below)
                || prompt.input_start.is_some_and(|(row, _)| draft || below(row));
        }
        let kept = |row: &u64| *row < bottom;
        for prompt in &mut self.prompts {
            prompt.start_row = prompt.start_row.filter(kept);
            prompt.input_start = prompt.input_start.filter(|(row, _)| kept(row));
            prompt.output_start_row = prompt.output_start_row.filter(kept);
            prompt.end_row = prompt.end_row.filter(kept);
        }
        let semantic = &mut self.semantic;
        semantic.last_secondary_row = semantic.last_secondary_row.filter(kept);
        if semantic.anchor.is_some_and(|row| !kept(&row)) {
            semantic.anchor = None;
            semantic.generation = semantic.generation.saturating_add(1);
        }
    }

    /// Record an OSC 133 `C` (output-start) marker in the newest region; a duplicate keeps the
    /// first row. Updates the pinned run when that region is the one it waits on.
    pub fn record_output_start(&mut self) {
        self.record_output_start_marked(false);
    }

    /// [`Self::record_output_start`], noting whether the marker was `authenticated` by the pane's
    /// shell token; the pinned run keeps that for its own C.
    pub fn record_output_start_marked(&mut self, authenticated: bool) {
        let row = self.cursor_absolute_row();
        // A pending wrap leaves the cursor on the last column, whose character is already typed,
        // so C then sits past the full row rather than on that character.
        let col = if self.pending_wrap {
            self.cols
        } else {
            // When: no wrap is `pending_wrap`, C sits on the cursor's own column.
            self.cursor.col.min(self.cols.saturating_sub(1))
        };
        let token = self.row_token(row);
        let Some(last) = self.prompts.back_mut().filter(|last| !last.output_seen) else {
            // When: `back_mut` finds no region, or its `output_seen` is set, the first C stands.
            return;
        };
        let now = Instant::now();
        last.output_seen = true;
        last.output_start_row = Some(row);
        last.output_start_col = col;
        last.output_start_at = Some(now);
        let seq = last.seq;
        let is_alt = self.is_alt();
        if let Some(run) =
            self.pinned_run.as_mut().filter(|run| run.seq == seq && run.alt == is_alt)
        {
            run.output_seen = true;
            run.output_start = Some(token);
            run.output_start_col = col;
            run.output_at = Some(now);
            run.output_authenticated = authenticated;
        }
    }

    /// Record an OSC 133 `D` (command-end) marker. Updates the most recent
    /// prompt region in place; a stray `D` without a prior `A` is ignored.
    pub fn record_prompt_end(&mut self, exit_code: Option<i32>) {
        self.record_prompt_end_marked(exit_code, false);
    }

    /// [`Self::record_prompt_end`], noting whether the marker was `authenticated`. A later D
    /// replaces an earlier one's exit and trust, so the shell's real D outranks a forged one.
    pub fn record_prompt_end_marked(&mut self, exit_code: Option<i32>, authenticated: bool) {
        self.record_prompt_end_sourced(exit_code, None, authenticated);
    }

    /// [`Self::record_prompt_end_marked`] with the `source` the D named, kept beside its code on
    /// the pinned run: a later D replaces the code, the source and the trust together.
    pub fn record_prompt_end_sourced(
        &mut self,
        exit_code: Option<i32>,
        source: Option<ExitSource>,
        authenticated: bool,
    ) {
        let row = self.cursor_absolute_row();
        let col = self.cursor.col;
        let token = self.row_token(row);
        let Some(last) = self.prompts.back_mut() else {
            // When: `back_mut` finds no region, the stray D names nothing.
            return;
        };
        last.end_row = Some(row);
        last.end_col = col;
        last.completed = true;
        last.exit_code = exit_code;
        last.end_at = Some(Instant::now());
        last.end_authenticated = authenticated;
        let seq = last.seq;
        let is_alt = self.is_alt();
        if let Some(run) =
            self.pinned_run.as_mut().filter(|run| run.seq == seq && run.alt == is_alt)
        {
            run.end = Some(token);
            run.end_col = col;
            run.exit = Some(exit_code);
            run.end_authenticated = authenticated;
            run.exit_source = source;
        }
    }

    /// All recorded prompt regions in chronological order.
    pub fn prompts(&self) -> impl Iterator<Item = &PromptRegion> {
        self.prompts.iter()
    }

    /// Number of recorded prompt regions.
    pub fn prompts_len(&self) -> usize {
        self.prompts.len()
    }

    /// The primary screen's regions, also while the alternate screen is active, when they sit
    /// in the saved primary state.
    fn primary_prompts(&self) -> &VecDeque<PromptRegion> {
        self.alt_screen.as_ref().map_or(&self.prompts, |saved| &saved.prompts)
    }

    /// The primary screen: the live grid, or the saved one while the alternate screen is active.
    /// Command spans index its rows.
    pub fn primary_screen(&self) -> &Grid {
        self.alt_screen.as_deref().unwrap_or(self)
    }

    /// The newest primary-screen region that has both C and D, as a command output span.
    pub fn last_completed_command(&self) -> Option<CommandSpan> {
        self.primary_prompts().iter().rev().find(|region| ran_command(region)).map(command_span)
    }

    /// The primary-screen region `seq` as a command output span, when it has both C and D; `None`
    /// once the region was evicted or before its command finished.
    pub fn completed_command(&self, seq: u64) -> Option<CommandSpan> {
        self.primary_prompts()
            .iter()
            .find(|region| region.seq == seq && ran_command(region))
            .map(command_span)
    }

    /// The primary screen's settled commands, newest first, at most `limit` of them. Only a
    /// settled region is listed, so a D printed by a still-running program never lists it.
    pub fn command_regions(&self, limit: usize) -> Vec<CommandRegion> {
        self.primary_prompts()
            .iter()
            .rev()
            .filter(|region| region.settled && ran_command(region))
            .take(limit)
            .map(|region| CommandRegion {
                seq: region.seq,
                input_start: region.input_start,
                output_start_row: region.output_start_row,
                output_start_col: region.output_start_col,
                output_start_at: region.output_start_at,
                end_row: region.end_row,
                end_col: region.end_col,
                end_at: region.end_at,
                exit_code: region.exit_code,
                end_authenticated: region.end_authenticated,
            })
            .collect()
    }

    /// The newest region on the active screen, the one a command typed now would run in.
    pub fn newest_prompt(&self) -> Option<&PromptRegion> {
        self.prompts.back()
    }

    /// Pin the run waiting on region `seq`; refused when a run is already pinned or `seq` is not
    /// the newest region on the active screen.
    pub fn pin_run(&mut self, seq: u64) -> bool {
        if self.pinned_run.is_some() || self.prompts.back().map(|region| region.seq) != Some(seq) {
            // When: a run is already pinned or `seq` is not the newest region, nothing is pinned.
            return false;
        }
        self.pinned_run = Some(PinnedRun {
            seq,
            alt: self.is_alt(),
            output_seen: false,
            output_start: None,
            output_start_col: 0,
            output_at: None,
            end: None,
            end_col: 0,
            exit: None,
            evicted: false,
            prompt_after_end: false,
            output_authenticated: false,
            end_authenticated: false,
            exit_source: None,
        });
        true
    }

    /// The pinned run's progress, if a run is pinned.
    pub fn pinned_run(&self) -> Option<PinnedRun> {
        self.pinned_run
    }

    /// Release the pinned run, returning its final progress.
    pub fn unpin_run(&mut self) -> Option<PinnedRun> {
        self.pinned_run.take()
    }

    /// The stable token naming absolute row `abs` on the active screen.
    pub fn row_token(&self, abs: u64) -> RowToken {
        let base = self.lines_scrolled.saturating_sub(self.scrollback.len() as u64);
        RowToken { line: base.saturating_add(abs), alt: self.is_alt() }
    }

    /// The absolute row `token` names, or `None` when it left history or belongs to the other
    /// screen.
    pub fn resolve_row(&self, token: RowToken) -> Option<u64> {
        if token.alt != self.is_alt() {
            // When: `token.alt` differs from the active screen, the row is not on this screen.
            return None;
        }
        let base = self.lines_scrolled.saturating_sub(self.scrollback.len() as u64);
        let abs = token.line.checked_sub(base)?;
        (abs < self.scrollback.len() as u64 + u64::from(self.rows)).then_some(abs)
    }

    /// Visible-region row of a prompt region, if it currently lies inside
    /// the visible window. Used by the renderer to draw the gutter caret.
    pub fn prompt_visible_row(&self, prompt: &PromptRegion) -> Option<u16> {
        let scrollback = self.scrollback.len() as u64;
        let rel = prompt.start_row?.checked_sub(scrollback)?;
        if rel < self.rows as u64 {
            Some(rel as u16)
        } else {
            // When: `rel >= self.rows`, the prompt has no visible row.
            None
        }
    }

    /// Find the prompt whose absolute start row is the largest one strictly
    /// less than `from_absolute_row`. Used by the "scroll to previous
    /// prompt" action; regions whose start left history are skipped.
    pub fn prompt_before(&self, from_absolute_row: u64) -> Option<&PromptRegion> {
        self.prompts
            .iter()
            .rev()
            .find(|prompt| prompt.start_row.is_some_and(|row| row < from_absolute_row))
    }

    /// Find the prompt whose absolute start row is the smallest one strictly
    /// greater than `from_absolute_row`. Used by the "scroll to next
    /// prompt" action; regions whose start left history are skipped.
    pub fn prompt_after(&self, from_absolute_row: u64) -> Option<&PromptRegion> {
        self.prompts
            .iter()
            .find(|prompt| prompt.start_row.is_some_and(|row| row > from_absolute_row))
    }

    /// Rebase every region after `removed` rows left the front of history, or were discarded by a
    /// scroll with history off: a coordinate on a removed row becomes `None`. A region whose start
    /// left is kept while its command is running (C seen, no D), while it is the pinned run's, so a
    /// long command's completion is not lost, or while it is the newest and has no C, so readiness
    /// refuses its lost prompt instead of reading an older one; any other such region is dropped.
    #[inline]
    pub(super) fn rebase_prompts_after_drain(&mut self, removed: u64) {
        if !self.prompts.is_empty() {
            self.rebase_open_prompts(removed);
        }
    }

    fn rebase_open_prompts(&mut self, removed: u64) {
        let rebase = |row: Option<u64>| row.and_then(|row| row.checked_sub(removed));
        // The pinned run's region is kept until the run ends, so its C and D still reach the pin.
        let is_alt = self.is_alt();
        let pinned = self.pinned_run.filter(|run| run.alt == is_alt).map(|run| run.seq);
        let open_newest =
            self.prompts.back().filter(|prompt| !prompt.output_seen).map(|prompt| prompt.seq);
        self.prompts.retain_mut(|prompt| {
            let start = rebase(prompt.start_row);
            let running = prompt.output_seen && !prompt.completed;
            let kept = Some(prompt.seq) == pinned || Some(prompt.seq) == open_newest;
            if start.is_none() && !running && !kept {
                // When: the start left history and the region is neither `running` nor `kept` (the
                // pinned run's or the open newest), nothing can still complete it.
                return false;
            }
            prompt.start_row = start;
            prompt.input_start =
                prompt.input_start.and_then(|(row, col)| Some((row.checked_sub(removed)?, col)));
            // The first B is still recorded. Only a fresh A/B pair can replace its evicted row.
            prompt.input_proof_lost |=
                prompt.input_start_at.is_some() && prompt.input_start.is_none();
            prompt.output_start_row = rebase(prompt.output_start_row);
            prompt.end_row = rebase(prompt.end_row);
            true
        });
    }
}

/// Only the input row excludes the prompt's prefix; every later row can contain a draft.
fn draft_start(abs: u64, input_row: u64, input_col: u16) -> usize {
    if abs == input_row {
        usize::from(input_col)
    } else {
        // When: abs follows input_row, the full line belongs to the possible draft.
        0
    }
}

/// Whether `region` ran a command: C and D were both seen.
fn ran_command(region: &PromptRegion) -> bool {
    region.output_seen && region.completed
}

/// `region`'s output span, from C up to where the latest D arrived.
fn command_span(region: &PromptRegion) -> CommandSpan {
    CommandSpan {
        seq: region.seq,
        output_start_row: region.output_start_row,
        output_start_col: region.output_start_col,
        end_row: region.end_row,
        end_col: region.end_col,
        exit_code: region.exit_code,
        output_truncated: region.output_start_row.is_none(),
    }
}

#[cfg(test)]
#[path = "grid_prompts_tests.rs"]
mod grid_prompts_tests;

#[cfg(test)]
#[path = "grid_prompts_trust_tests.rs"]
mod grid_prompts_trust_tests;

#[cfg(test)]
#[path = "grid_prompts_history_tests.rs"]
mod grid_prompts_history_tests;
