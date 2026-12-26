//! Undo history of the editable line that was edited last.
//! One history exists at a time. A line takes it over the first time it is edited after another line was, and the steps of the other line are gone; a line that is edited again before any other keeps its steps.
//! A step is the whole text with the caret and the selection anchor as the edit left them. A line is bounded in length and the history in steps, so whole texts cost less than the bookkeeping of differences would.
//! Typed characters join into runs. A run ends with a blank, with any other edit and with a caret that moved, so one undo takes back about a word.
//! A text the caller replaced between two edits, such as a field cleared after it was submitted, is recorded as a step when the line is edited next, so the replacement can be undone as well.

/// Most steps kept. The oldest are dropped first.
const MAX_STEPS: usize = 128;

struct Step {
    text: String,
    cursor: usize,
    anchor: usize,
    /// Typed characters that follow join this step instead of adding one.
    open: bool,
}

pub struct UndoLog {
    /// Identity of the line the steps belong to.
    owner: u64,
    steps: Vec<Step>,
    /// Index of the step that equals the text of the line.
    at: usize,
}

impl UndoLog {
    pub fn new() -> UndoLog {
        UndoLog { owner: 0, steps: Vec::new(), at: 0 }
    }

    /// States the line that is about to be edited and its text before the edit. Another line starts the history afresh; a text that differs from the current step was replaced by the caller and becomes a step.
    pub fn sync(&mut self, owner: u64, text: &str, cursor: usize, anchor: usize) {
        if self.owner != owner || self.steps.is_empty() {
            self.owner = owner;
            self.steps.clear();
            self.steps.push(Step { text: text.to_string(), cursor, anchor, open: false });
            self.at = 0;
        } else if self.steps[self.at].text != text {
            self.record(text, cursor, anchor, None);
        }
    }

    /// Records the text after an edit. `typed` is the last character of an edit made by typing alone, and `None` for every other edit. Steps that could be redone are dropped.
    pub fn record(&mut self, text: &str, cursor: usize, anchor: usize, typed: Option<char>) {
        if self.steps.is_empty() {
            return;
        }
        self.steps.truncate(self.at + 1);
        let step = Step { text: text.to_string(), cursor, anchor, open: typed.is_some_and(|c| !c.is_whitespace()) };
        if typed.is_some() && self.steps[self.at].open {
            self.steps[self.at] = step;
            return;
        }
        if self.steps.len() == MAX_STEPS {
            self.steps.remove(0);
        }
        self.steps.push(step);
        self.at = self.steps.len() - 1;
    }

    /// Ends the run of typing of a line, so the next typed character starts a step of its own. Does nothing for a line the steps do not belong to.
    pub fn close_run(&mut self, owner: u64) {
        if self.owner == owner {
            if let Some(step) = self.steps.get_mut(self.at) {
                step.open = false;
            }
        }
    }

    /// Steps back. Returns the text, the caret and the anchor to restore, or `None` at the oldest step.
    pub fn undo(&mut self) -> Option<(&str, usize, usize)> {
        if self.at == 0 {
            return None;
        }
        self.at -= 1;
        self.restore()
    }

    /// Steps forward again, or returns `None` at the newest step.
    pub fn redo(&mut self) -> Option<(&str, usize, usize)> {
        if self.at + 1 >= self.steps.len() {
            return None;
        }
        self.at += 1;
        self.restore()
    }

    fn restore(&mut self) -> Option<(&str, usize, usize)> {
        let step = self.steps.get_mut(self.at)?;
        step.open = false;
        Some((step.text.as_str(), step.cursor, step.anchor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_joins_into_runs_that_end_at_a_blank() {
        let mut log = UndoLog::new();
        log.sync(1, "", 0, 0);
        log.record("a", 1, 1, Some('a'));
        log.record("ab", 2, 2, Some('b'));
        log.record("ab ", 3, 3, Some(' '));
        log.record("ab c", 4, 4, Some('c'));
        assert_eq!(log.undo(), Some(("ab ", 3, 3)));
        assert_eq!(log.undo(), Some(("", 0, 0)));
        assert_eq!(log.undo(), None);
        assert_eq!(log.redo(), Some(("ab ", 3, 3)));

        // A new edit drops what could be redone.
        log.record("ab", 2, 2, None);
        assert_eq!(log.redo(), None);
        assert_eq!(log.undo(), Some(("ab ", 3, 3)));
    }

    #[test]
    fn a_moved_caret_ends_a_run() {
        let mut log = UndoLog::new();
        log.sync(1, "", 0, 0);
        log.record("x", 1, 1, Some('x'));
        log.close_run(2);
        log.record("xy", 2, 2, Some('y'));
        assert_eq!(log.undo(), Some(("", 0, 0)));

        log.record("x", 1, 1, Some('x'));
        log.close_run(1);
        log.record("yx", 1, 1, Some('y'));
        assert_eq!(log.undo(), Some(("x", 1, 1)));
    }

    #[test]
    fn a_replaced_text_is_a_step_and_another_line_starts_afresh() {
        let mut log = UndoLog::new();
        log.sync(1, "one", 3, 3);
        log.sync(1, "", 0, 0);
        assert_eq!(log.undo(), Some(("one", 3, 3)));
        log.sync(2, "two", 3, 3);
        assert_eq!(log.undo(), None);
        assert_eq!(log.redo(), None);
    }

    #[test]
    fn the_oldest_steps_are_dropped() {
        let mut log = UndoLog::new();
        log.sync(1, "", 0, 0);
        for k in 0..2 * MAX_STEPS {
            log.record(&k.to_string(), 0, 0, None);
        }
        let mut undone = 0;
        while log.undo().is_some() {
            undone += 1;
        }
        assert_eq!(undone, MAX_STEPS - 1);
    }
}