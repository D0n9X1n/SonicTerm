use super::*;

#[cfg(test)]
thread_local! {
    // Count per-character grid dispatches, not the number of cells a run paints.
    pub(super) static SCALAR_GRAPHICS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // Count actual erase-cell constructions independently of concurrent parser tests.
    pub(super) static ERASE_FILL_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Constant-size classification of the only supported DECRQSS selector.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DecrqssRequest {
    Empty,
    Sgr,
    Unsupported,
}

fn parse_ext_color<'params>(
    slice: &[u16],
    iter: &mut impl Iterator<Item = &'params [u16]>,
) -> Option<Color> {
    if slice.len() > 1 {
        // When: slice contains colon subparameters, parse it alone so malformed colors cannot consume the next SGR.
        return match slice {
            [_, 5, index] => Some(Color::Indexed(u8::try_from(*index).ok()?)),
            [_, 2, red, green, blue] | [_, 2, 0, red, green, blue] => Some(Color::Rgb(
                u8::try_from(*red).ok()?,
                u8::try_from(*green).ok()?,
                u8::try_from(*blue).ok()?,
            )),
            _ => None,
        };
    }
    // Semicolon parameters retain their existing consumption and conversion behavior.
    let mode = iter.next()?.first().copied()?;
    match mode {
        5 => Some(Color::Indexed(iter.next()?.first().copied()? as u8)),
        2 => {
            let red = iter.next()?.first().copied()? as u8;
            let green = iter.next()?.first().copied()? as u8;
            let blue = iter.next()?.first().copied()? as u8;
            Some(Color::Rgb(red, green, blue))
        }
        _ => None,
    }
}

impl Performer {
    pub(super) fn new(
        grid: Grid,
        reply_tx: Option<Sender<Vec<u8>>>,
        staging_pool: Arc<CaptureStagingPool>,
    ) -> Self {
        Self {
            grid,
            shell_token: None,
            shell_authenticated: false,
            shell_state: super::ShellIntegrationState::None,
            shell_input_seen: None,
            section_commands: Default::default(),
            fg: Color::Default,
            bg: Color::Default,
            flags: CellFlags::empty(),
            underline_style: UnderlineStyle::Single,
            underline_color: None,
            events: Vec::new(),
            hyperlinks: HyperlinkRegistry::new(),
            current_hyperlink: None,
            charsets: Default::default(),
            hyperlink_reclaim_scanned_at: 0,
            hyperlink_reclaim_backoff: 0,
            saved_cursors: [None; 2],
            bracketed_paste: false,
            paste_events: false,
            paste_events_resets: 0,
            mouse_format: MouseFormat::X10,
            app_cursor_keys: false,
            app_keypad: false,
            backarrow_key: false,
            newline_mode: false,
            origin_mode: false,
            modify_other_keys: 0,
            win32_input: false,
            keyboard_protocol_epoch: 0,
            mouse_tracking: MouseTracking::default(),
            focus_reporting: false,
            synchronized_output: false,
            sync_epoch: 0,
            sync_resets: 0,
            title: None,
            icon_title: None,
            user_vars: Arc::default(),
            program_status: Arc::default(),
            program_status_dirty: false,
            program_status_unseen: Arc::default(),
            program_status_refusals: 0,
            cwd: None,
            osc7_cwd: None,
            cwd_revision: 0,
            reply_tx,
            captured_replies: std::cell::RefCell::new(None),
            reply_queue_full_warned: std::sync::atomic::AtomicBool::new(false),
            color_overrides: sonicterm_types::ColorOverrides::default(),
            theme_fg: None,
            theme_bg: None,
            theme_cursor: None,
            theme_selection_bg: None,
            theme_selection_fg: None,
            theme_cursor_text: None,
            theme_palette: [None; 16],
            theme_color_scheme: None,
            reported_theme: None,
            color_scheme_updates: false,
            grapheme_clusters: false,
            cursor_request: None,
            cursor_visible: true,
            kitty_notifications: kitty_notify::KittyNotifications::default(),
            report_cell_px: None,
            scroll_top: None,
            scroll_bottom: None,
            fast_path_ready: true,
            last_printed_char: None,
            tap: None,
            dcs_capture: None,
            staging_pool,
            kitty_transfer: None,
            decrqss: None,
            decrqss_awaiting_backslash: false,
            kitty_kbd_flags: [Vec::new(), Vec::new()],
            pointer_shape: super::vt_pointer_shape::PointerShapeState::default(),
            image_yield: false,
            may_hold_images: false,
            told_image_erase: None,
        }
    }

    /// Resolve the active scroll region, defaulting to the full
    /// visible grid when DECSTBM has not been set. Used by every
    /// scroll-emitting opcode (CSI S, CSI T, IND-at-bottom-margin,
    /// RI-at-top-margin).
    pub(super) fn effective_scroll_region(&self) -> (u16, u16) {
        let rows = self.grid.rows;
        let top = self.scroll_top.unwrap_or(0);
        let bot = self.scroll_bottom.unwrap_or(rows.saturating_sub(1));
        (top, bot)
    }

    /// The row `count` rows up, stopping at the scroll region's top margin, or at the first row
    /// when the cursor is already above that margin.
    pub(super) fn row_above(&self, count: u16) -> u16 {
        let (top, _) = self.effective_scroll_region();
        let row = self.grid.cursor.row;
        let limit = if row >= top { top } else { 0 };
        row.saturating_sub(count).max(limit)
    }

    /// The row `count` rows down, stopping at the scroll region's bottom margin, or at the last row
    /// when the cursor is already below that margin. The count is the program's own number, so the
    /// sum saturates before it is limited.
    pub(super) fn row_below(&self, count: u16) -> u16 {
        let (_, bottom) = self.effective_scroll_region();
        let row = self.grid.cursor.row;
        let last = self.grid.rows.saturating_sub(1);
        let limit = if row <= bottom { bottom } else { last };
        row.saturating_add(count).min(limit)
    }

    pub(super) fn advance_hard_line(&mut self, fill: Cell, carriage_return: bool) {
        // LF, IND and NEL all end input an OSC 133 I said runs to the end of the line.
        self.grid.end_semantic_line();
        let (top, bottom) = self.effective_scroll_region();
        let col = self.grid.physical_cursor_col();
        let col = if carriage_return { 0 } else { col };
        let mut row = self.grid.cursor.row;
        if row == bottom {
            // The control's fill applies only to the newly exposed row inside the active region.
            self.grid.scroll_region_up_with(top, bottom, 1, fill);
        } else {
            // When: `row != bottom`, physical bounds protect rows below the scroll region.
            row = row.saturating_add(1).min(self.grid.rows.saturating_sub(1));
        }
        self.grid.goto_hard_line(row, col);
    }

    // Ordering: reply_queue_full_warned uses Relaxed because it suppresses duplicate warnings without publishing reply bytes.
    pub(super) fn reply(&self, bytes: &[u8]) {
        if let Some(captured) = self.captured_replies.borrow_mut().as_mut() {
            // When: captured_replies is enabled, stage one dispatch before yielding; a color request's payload is bounded.
            captured.extend_from_slice(bytes);
            return;
        }
        if let Some(tx) = &self.reply_tx {
            match tx.try_send(bytes.to_vec()) {
                Ok(()) => {
                    self.reply_queue_full_warned.store(false, std::sync::atomic::Ordering::Relaxed);
                }
                Err(crossbeam_channel::TrySendError::Full(_)) => {
                    if !self
                        .reply_queue_full_warned
                        .swap(true, std::sync::atomic::Ordering::Relaxed)
                    {
                        tracing::warn!("terminal reply dropped because the reply queue is full");
                    }
                }
                Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
                    // When: TrySendError::Disconnected means no host can receive bytes, so dropping the reply avoids blocking parser progress.
                }
            }
        }
    }

    pub(super) fn reset_last_printed_char(&mut self) {
        self.last_printed_char = None;
    }

    /// Blank cell with current colors but no underline. This is the Sonic Grid
    /// equivalent of WezTerm/xterm background-color erase (BCE): ED/EL/ECH,
    /// inserted blanks, deleted-cell fill, and scroll-fill rows inherit the
    /// app's active colors instead of falling back to the terminal theme.
    pub(super) fn erase_fill_cell(&self) -> Cell {
        #[cfg(test)]
        ERASE_FILL_BUILDS.set(ERASE_FILL_BUILDS.get() + 1);
        let mut flags = self.flags;
        // Erased blanks retain colors, not underline ink; explicitly printed spaces keep their SGR rendition.
        flags.remove(CellFlags::WIDE | CellFlags::WIDE_CONT | CellFlags::UNDERLINE);
        let mut cell = Cell::plain(' ', self.fg, self.bg, flags);
        cell.set_hyperlink(self.current_hyperlink);
        cell
    }

    /// The stream has verified width-one ASCII. Each row takes its share of the run in one write;
    /// only the character that triggers a wrap is printed alone, because only a wrap can consume
    /// the scroll region and the styled erase cell.
    pub(super) fn print_ascii_run(&mut self, bytes: &[u8]) {
        if self.charsets.graphics_active() || self.grid.insert_mode() {
            // When: graphics_active or insert_mode is true, each character is mapped or makes room.
            for &byte in bytes {
                self.print_graphic(char::from(byte));
            }
            return;
        }
        let mut rest = bytes;
        while let Some(&first) = rest.first() {
            if self.grid.pending_wrap() && self.scroll_top.is_none() && self.scroll_bottom.is_none()
            {
                // Without margins the wrap needs only the fill, and then the run goes on in bulk.
                self.grid.wrap_pending_line(self.erase_fill_cell());
            }
            let room = usize::from(self.grid.cols.saturating_sub(self.grid.cursor.col));
            if self.grid.pending_wrap() || room == 0 {
                // When: pending_wrap or a cursor sentinel left by a mode change can scroll, preserve the full wrap rendition.
                self.print_graphic(char::from(first));
                rest = &rest[1..];
                continue;
            }
            let (segment, after) = rest.split_at(room.min(rest.len()));
            rest = after;
            if self.put_ascii_segment(segment) {
                // When: put_ascii_segment took the whole segment, nothing in it is left to print.
                continue;
            }
            // The segment fits on this row, so no character in it wraps, and a refusing row is
            // asked once rather than again for every character.
            for &byte in segment {
                self.write_graphic(char::from(byte), None, Cell::default());
            }
        }
    }

    /// Run a whole CSI whose parameters are numbers and separators, when it changes colors, moves the
    /// cursor or edits cells. Any other changes nothing here and belongs to vte.
    pub(super) fn run_plain_csi(&mut self, text: &[u8], action: u8) -> bool {
        // As many values as vte keeps, and for each whether a colon ties it to the one before.
        let mut values = [0u16; 32];
        let mut tied = [false; 33];
        let mut count = 0;
        let mut grouped = false;
        for &byte in text {
            match byte {
                b'0'..=b'9' => {
                    values[count] =
                        values[count].saturating_mul(10).saturating_add(u16::from(byte - b'0'));
                }
                b';' | b':' if count + 1 < values.len() => {
                    count += 1;
                    tied[count] = byte == b':';
                    grouped |= tied[count];
                }
                _ => {
                    // When: byte is neither, or one value too many, vte decides what it means.
                    return false;
                }
            }
        }
        if action != b'm' {
            // When: action is not `m`, only a function without grouped values is run here.
            if grouped {
                // When: grouped values belong to no function here, vte ignores the sequence.
                return false;
            }
            let known = self.edit_screen(char::from(action), values[0], values[1]);
            if known && action != b'b' {
                self.reset_last_printed_char();
            }
            self.fast_path_ready |= known;
            return known;
        }
        self.reset_last_printed_char();
        let values = &values[..=count];
        if grouped {
            // A new parameter starts at each value that no colon ties to the one before.
            self.apply_sgr(values.chunk_by({
                let mut next = 0;
                let tied = &tied;
                move |_, _| {
                    next += 1;
                    tied[next]
                }
            }));
        } else {
            // When: grouped is false, every value is a parameter of its own.
            self.apply_sgr(values.iter().map(std::slice::from_ref));
        }
        self.fast_path_ready = true;
        true
    }

    /// Print valid text without C0 controls, stopping before a C1 control. Return the bytes taken.
    pub(super) fn print_text_run(&mut self, text: &str) -> usize {
        let plain = self.current_hyperlink.is_none()
            && self.underline_style == UnderlineStyle::Single
            && self.underline_color.is_none()
            && self.tap.is_none()
            && !self.charsets.graphics_active()
            && !self.grid.insert_mode();
        let mut offset = 0;
        while let Some(character) = text[offset..].chars().next() {
            if plain {
                // When: plain holds, no cell needs rare attributes or the tap, so write in bulk.
                let run = self.text_without_joins(&text[offset..]);
                if !run.is_empty()
                    && self.grid.pending_wrap()
                    && self.scroll_top.is_none()
                    && self.scroll_bottom.is_none()
                {
                    // Without margins the wrap needs only the fill, and then the run goes on in bulk.
                    self.grid.wrap_pending_text(character, self.erase_fill_cell());
                }
                let (taken, last) =
                    self.grid.put_text_run(run, self.fg, self.bg, self.graphic_flags());
                if let Some(last) = last {
                    // When: last is a character, the grid took text up to it; ask again after it.
                    self.last_printed_char = Some(last);
                    offset += taken;
                    continue;
                }
            }
            if ('\u{80}'..='\u{9f}').contains(&character) {
                // When: character is a C1 control, vte decides what it does.
                break;
            }
            self.print_graphic(character);
            offset += character.len_utf8();
        }
        offset
    }

    /// Write a segment that fits on the cursor's row at once, or return false with nothing changed.
    fn put_ascii_segment(&mut self, segment: &[u8]) -> bool {
        let plain = self.current_hyperlink.is_none()
            && self.underline_style == UnderlineStyle::Single
            && self.underline_color.is_none();
        let flags = self.graphic_flags();
        let taken = if plain {
            self.grid.try_put_ascii_run(segment, self.fg, self.bg, flags)
        } else {
            // When: `plain` is false, each cell carries the link or underline style.
            self.grid.try_put_linked_ascii_run(
                segment,
                self.fg,
                self.bg,
                flags,
                self.current_hyperlink,
                self.underline_style,
                self.underline_color,
            )
        };
        if !taken {
            // When: `taken` is false, the row refused the segment and the caller prints each character.
            return false;
        }
        // REP repeats the segment's last character, and an armed tap observes every graphic in order.
        self.last_printed_char = segment.last().copied().map(char::from);
        if let Some(tap) = self.tap.as_mut() {
            for &byte in segment {
                tap.push(char::from(byte));
            }
        }
        true
    }

    /// The start of `text` that no cluster before it can go on with, or all of it while the program
    /// does not count clusters.
    fn text_without_joins<'text>(&self, text: &'text str) -> &'text str {
        if !self.grapheme_clusters {
            // When: grapheme_clusters is off, only a zero-width character joins a cell.
            return text;
        }
        let end = text.find(Grid::may_join_cluster).unwrap_or(text.len());
        &text[..end]
    }

    /// Join `character` to the cluster just printed, if mode 2027 is on and it goes on with it.
    fn join_cluster(&mut self, character: char) -> bool {
        if !self.grapheme_clusters
            || self.last_printed_char.is_none()
            || !Grid::may_join_cluster(character)
        {
            // When: grapheme_clusters is off, or a function ran since last_printed_char, nothing joins.
            return false;
        }
        let region = (self.scroll_top.is_some() || self.scroll_bottom.is_some())
            .then(|| self.effective_scroll_region());
        if !self.grid.join_cluster(character, region, self.erase_fill_cell()) {
            // When: join_cluster refuses, the character starts a cluster of its own.
            return false;
        }
        self.last_printed_char = Some(character);
        if let Some(tap) = self.tap.as_mut() {
            // A stream reader armed the `tap`: the joined character is recorded too.
            tap.push(character);
        }
        true
    }

    pub(super) fn print_graphic(&mut self, character: char) {
        let character = self.charsets.map(character);
        if self.join_cluster(character) {
            // When: join_cluster took the character, it has no cell of its own.
            return;
        }
        // The grid's widest Unicode scalar is U+17D8 (three columns). Leave the
        // exact width lookup to the grid, including combining marks at the margin.
        if !character.is_ascii()
            && !self.grid.pending_wrap()
            && self.grid.cols.saturating_sub(self.grid.cursor.col) >= 3
        {
            // When: the non-ASCII character fits without a wrap, no scroll can use a linked blank.
            self.write_graphic(character, None, Cell::default());
            return;
        }
        let region = (self.scroll_top.is_some() || self.scroll_bottom.is_some())
            .then(|| self.effective_scroll_region());
        self.write_graphic(character, region, self.erase_fill_cell());
    }

    fn graphic_flags(&self) -> CellFlags {
        let mut flags = self.flags;
        // A cell printed while the shell's OSC 133 state is input is typed input click-to-move counts.
        if matches!(self.grid.semantic().mode, SemanticMode::Input { .. }) {
            flags |= CellFlags::PROMPT_INPUT;
        }
        flags
    }

    fn write_graphic(&mut self, character: char, region: Option<(u16, u16)>, fill: Cell) {
        #[cfg(test)]
        SCALAR_GRAPHICS.set(SCALAR_GRAPHICS.get() + 1);
        self.grid.put_char_styled_in_region(
            character,
            self.fg,
            self.bg,
            self.graphic_flags(),
            self.current_hyperlink,
            self.underline_style,
            self.underline_color,
            region,
            fill,
        );
        self.last_printed_char = Some(character);
        if let Some(tap) = self.tap.as_mut() {
            // A stream reader armed the `tap`: the printed character is recorded too.
            tap.push(character);
        }
    }

    pub(super) fn clear_decrqss(&mut self) {
        self.decrqss = None;
        self.decrqss_awaiting_backslash = false;
    }

    pub(super) fn observe_decrqss_terminator(&mut self, byte: u8) {
        let Some(request) = self.decrqss else {
            // When: decrqss is absent, ordinary escape and media handling retain byte ownership.
            return;
        };
        let complete = if self.decrqss_awaiting_backslash {
            self.clear_decrqss();
            byte == b'\\'
        } else {
            // When: decrqss_awaiting_backslash is false, distinguish payload from cancellation or the start of ST.
            match byte {
                0x9c => {
                    self.clear_decrqss();
                    true
                }
                0x1b => {
                    self.decrqss_awaiting_backslash = true;
                    false
                }
                0x18 | 0x1a => {
                    self.clear_decrqss();
                    false
                }
                0x7f..=0xff => {
                    // Ignored vte payload bytes must still invalidate the selector.
                    self.decrqss = Some(DecrqssRequest::Unsupported);
                    false
                }
                _ => false,
            }
        };
        if complete {
            // When: complete is true, request selects a truthful Sgr reply or an unsupported-selector response.
            if request == DecrqssRequest::Sgr {
                // Serialize the current rendition rather than an assumed probe result.
                self.reply_current_sgr();
            } else {
                // Unsupported selectors must not invent a status string.
                self.reply(b"\x1bP0$r\x1b\\");
            }
        }
    }

    fn reply_current_sgr(&self) {
        use std::fmt::Write as _;

        // Fixed rendition fields bound this reply independently of request length.
        let mut reply = String::from("\x1bP1$r0");
        for (flag, code) in [(CellFlags::BOLD, 1), (CellFlags::DIM, 2), (CellFlags::ITALIC, 3)] {
            if self.flags.contains(flag) {
                // When: flags contains this rendition bit, include its SGR code after the reset prefix.
                let _ = write!(reply, ";{code}");
            }
        }
        if self.flags.contains(CellFlags::UNDERLINE) {
            // When: UNDERLINE is active, preserve its exact style in the colon-form SGR selector.
            let style = match self.underline_style {
                UnderlineStyle::Single => 1,
                UnderlineStyle::Double => 2,
                UnderlineStyle::Curly => 3,
                UnderlineStyle::Dotted => 4,
                UnderlineStyle::Dashed => 5,
            };
            let _ = write!(reply, ";4:{style}");
        }
        for (flag, code) in [
            (CellFlags::BLINK, 5),
            (CellFlags::INVERSE, 7),
            (CellFlags::HIDDEN, 8),
            (CellFlags::STRIKETHROUGH, 9),
        ] {
            if self.flags.contains(flag) {
                // When: flags contains this rendition bit, include its SGR code after the reset prefix.
                let _ = write!(reply, ";{code}");
            }
        }
        for (code, color) in
            [(38, self.fg), (48, self.bg), (58, self.underline_color.unwrap_or(Color::Default))]
        {
            // String formatting is infallible; default colors are already represented by SGR 0.
            match color {
                Color::Default => {
                    // When: color is Default, the leading SGR reset already selects it.
                }
                Color::Indexed(index) => {
                    // When: color is Indexed, report its palette index rather than resolving it to RGB.
                    let _ = write!(reply, ";{code};5;{index}");
                }
                Color::Rgb(red, green, blue) => {
                    // When: color is Rgb, preserve all three truecolor components.
                    let _ = write!(reply, ";{code};2;{red};{green};{blue}");
                }
            }
        }
        reply.push_str("m\x1b\\");
        self.reply(reply.as_bytes());
    }

    pub(super) fn reset_attrs(&mut self) {
        self.fg = Color::Default;
        self.bg = Color::Default;
        self.flags = CellFlags::empty();
        self.underline_style = UnderlineStyle::Single;
        self.underline_color = None;
    }

    /// Show a hidden cursor. The host shows or hides it from events alone, so a reset says so.
    pub(super) fn show_cursor(&mut self) {
        if !self.cursor_visible {
            // The host still hides the cursor.
            self.cursor_visible = true;
            self.events.push(VtEvent::CursorVisibility(true));
        }
    }

    pub(super) fn reset_terminal(&mut self) {
        // A reset program leaves no progress behind; the host clears it.
        self.events.push(VtEvent::ProgramStateReset);
        // RIS cancels prior held input even when Win32 was already inactive.
        self.advance_keyboard_protocol_epoch();
        self.win32_input = false;
        self.reset_attrs();
        // A reset program has named no tab; the window title stays, as before.
        self.icon_title = None;
        // A reset program reports no status.
        self.end_program_status(|_| true);
        self.saved_cursors = [None; 2];
        self.bracketed_paste = false;
        self.set_paste_events(false);
        self.mouse_format = MouseFormat::X10;
        self.app_cursor_keys = false;
        self.app_keypad = false;
        self.backarrow_key = false;
        self.newline_mode = false;
        self.origin_mode = false;
        self.modify_other_keys = 0;
        self.mouse_tracking = MouseTracking::Off;
        self.focus_reporting = false;
        self.color_scheme_updates = false;
        self.grapheme_clusters = false;
        // RIS resets the palette a program set, but not its foreground, background or cursor.
        if self.clear_palette_overrides() {
            // A removed palette entry drew another color, so the pane repaints once.
            self.color_overrides.advance_generation();
        }
        self.kitty_notifications.clear();
        // A program's cursor request ends with the reset, so the host draws the configured cursor.
        if self.cursor_request.take().is_some() {
            self.events.push(VtEvent::CursorStyle(None));
        }
        self.show_cursor();
        self.set_synchronized_output(false);
        self.current_hyperlink = None;
        self.charsets = Default::default();
        self.scroll_top = None;
        self.scroll_bottom = None;
        self.last_printed_char = None;
        self.dcs_capture = None;
        self.clear_decrqss();
        for stack in &mut self.kitty_kbd_flags {
            stack.clear();
        }
        self.clear_pointer_shapes();
        self.grid.set_autowrap(true);
        self.grid.set_insert_mode(false);
        self.grid.reset_tab_stops();
        if self.grid.is_alt() {
            self.grid.leave_alt_screen();
        }
        self.grid.erase_screen_with(Cell::default());
        self.erase_images_in_display(2, (0, 0));
        self.grid.goto(0, 0);
        // The alternate screen's state left with it above; the primary's resets.
        self.grid.reset_semantic();
        // RIS drops all destinations, including those whose IDs remain in scrollback.
        // A retained history cell alone cannot prove its link still resolves.
        self.hyperlinks.clear();
        self.hyperlink_reclaim_backoff = 0;
        // Both stacks are empty and tracking is off, so the pane shows the text fallback.
        self.note_pointer_shape();
    }

    pub(super) fn apply_sgr<'params>(&mut self, mut iter: impl Iterator<Item = &'params [u16]>) {
        while let Some(slice) = iter.next() {
            let parameter = slice.first().copied().unwrap_or(0);
            // When: parameter selects a supported SGR mutation; unsupported values leave the current rendition unchanged for forward compatibility.
            match parameter {
                0 => self.reset_attrs(),
                1 => self.flags |= CellFlags::BOLD,
                2 => self.flags |= CellFlags::DIM,
                3 => self.flags |= CellFlags::ITALIC,
                4 => {
                    let style = slice.get(1).copied().unwrap_or(1);
                    match style {
                        0 => {
                            self.flags.remove(CellFlags::UNDERLINE);
                            self.underline_style = UnderlineStyle::Single;
                        }
                        1 => {
                            self.flags |= CellFlags::UNDERLINE;
                            self.underline_style = UnderlineStyle::Single;
                        }
                        2 => {
                            self.flags |= CellFlags::UNDERLINE;
                            self.underline_style = UnderlineStyle::Double;
                        }
                        3 => {
                            self.flags |= CellFlags::UNDERLINE;
                            self.underline_style = UnderlineStyle::Curly;
                        }
                        4 => {
                            self.flags |= CellFlags::UNDERLINE;
                            self.underline_style = UnderlineStyle::Dotted;
                        }
                        5 => {
                            self.flags |= CellFlags::UNDERLINE;
                            self.underline_style = UnderlineStyle::Dashed;
                        }
                        _ => {
                            self.flags |= CellFlags::UNDERLINE;
                            self.underline_style = UnderlineStyle::Single;
                        }
                    }
                }
                5 => self.flags |= CellFlags::BLINK,
                7 => self.flags |= CellFlags::INVERSE,
                8 => self.flags |= CellFlags::HIDDEN,
                9 => self.flags |= CellFlags::STRIKETHROUGH,
                21 => {
                    self.flags |= CellFlags::UNDERLINE;
                    self.underline_style = UnderlineStyle::Double;
                }
                22 => self.flags.remove(CellFlags::BOLD | CellFlags::DIM),
                23 => self.flags.remove(CellFlags::ITALIC),
                24 => {
                    self.flags.remove(CellFlags::UNDERLINE);
                    self.underline_style = UnderlineStyle::Single;
                }
                25 => self.flags.remove(CellFlags::BLINK),
                27 => self.flags.remove(CellFlags::INVERSE),
                28 => self.flags.remove(CellFlags::HIDDEN),
                29 => self.flags.remove(CellFlags::STRIKETHROUGH),
                30..=37 => self.fg = Color::Indexed((parameter - 30) as u8),
                39 => self.fg = Color::Default,
                40..=47 => self.bg = Color::Indexed((parameter - 40) as u8),
                49 => self.bg = Color::Default,
                90..=97 => self.fg = Color::Indexed((parameter - 90 + 8) as u8),
                100..=107 => self.bg = Color::Indexed((parameter - 100 + 8) as u8),
                38 => {
                    if let Some(color) = parse_ext_color(slice, &mut iter) {
                        self.fg = color;
                    }
                }
                48 => {
                    if let Some(color) = parse_ext_color(slice, &mut iter) {
                        self.bg = color;
                    }
                }
                58 => {
                    if let Some(color) = parse_ext_color(slice, &mut iter) {
                        // Malformed colors preserve the prior underline color, matching foreground and background.
                        self.underline_color = Some(color);
                    }
                }
                59 => self.underline_color = None,
                _ => {} // unknown — silently ignore for forward compat
            }
        }
    }
}

#[cfg(test)]
#[path = "vt_performer_tests.rs"]
mod vt_performer_tests;

#[cfg(test)]
#[path = "vt_performer_runs_tests.rs"]
mod vt_performer_runs_tests;
