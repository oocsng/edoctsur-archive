/// One replacement in char offsets of the document the change is applied to.
pub struct Repl {
    pub start: usize,
    pub remove: usize,
    pub insert: String,
    /// Index of the edit this came from, so results can be returned in input order.
    pub order: usize,
}

/// Non-overlapping replacements, ascending by `start`, applied at once.
pub type Change = Vec<Repl>;

/// On the undo stack `changes` are inverses, applied last to first. On the redo stack they are the
/// forward changes, applied first to last.
pub struct Group {
    pub changes: Vec<Change>,
    pub before: u64,
    pub after: u64,
}

#[derive(Default)]
pub struct History {
    pub undo: Vec<Group>,
    pub redo: Vec<Group>,
}
