use edoctsur_text::{Position, Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Position,
    pub head: Position,
}

impl Selection {
    pub fn caret(p: Position) -> Self {
        Selection { anchor: p, head: p }
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
    pub fn start(&self) -> Position {
        self.anchor.min(self.head)
    }
    pub fn end(&self) -> Position {
        self.anchor.max(self.head)
    }
    pub fn range(&self) -> Range {
        Range { start: self.start(), end: self.end() }
    }
}
