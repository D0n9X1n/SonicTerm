impl Model {
    /// The window holding native keyboard focus. It only reads fields.
    pub fn focused_window(&self) -> Option<WinId> {
        self.focus
    }

    /// The selected tab of window `win`, or `None` when the window is closed or unknown. It only
    /// reads fields.
    pub fn selected_tab(&self, win: WinId) -> Option<TabId> {
        self.windows.get(win).filter(|wnd| wnd.open).and_then(|wnd| wnd.active)
    }

    /// The selected pane (tree order) of the selected tab of window `win`, or `None` when the
    /// window has no selected tab. It only reads fields.
    pub fn selected_pane(&self, win: WinId) -> Option<usize> {
        let tab = self.selected_tab(win)?;
        self.tab_states.get(&tab).map(|st| st.active_pane)
    }
}
