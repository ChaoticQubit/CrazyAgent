use rusqlite::Connection;
use std::collections::BTreeMap;

/// The tables and indexes a store holds, each name with the text that made it, without its
/// spaces, so the same table written over other lines reads the same.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Shape(BTreeMap<String, String>);

impl Shape {
    /// The shape of a store. Input: its connection or open transaction. Output: the shape.
    ///
    /// # Errors
    ///
    /// SQLite's when the store cannot be read.
    pub(super) fn of(db: &Connection) -> rusqlite::Result<Self> {
        let mut statement = db.prepare(
            "SELECT name, sql FROM sqlite_schema
             WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        )?;
        let rows = statement.query_map([], |row| {
            let text: String = row.get(1)?;
            Ok((row.get(0)?, text.split_whitespace().collect()))
        })?;
        rows.collect::<rusqlite::Result<_>>().map(Self)
    }

    /// The shape some statements make in an empty store. Input: the statements. Output: the
    /// shape.
    ///
    /// # Errors
    ///
    /// SQLite's when a statement fails.
    pub(super) fn made_by(statements: &str) -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(statements)?;
        Self::of(&db)
    }

    /// Whether the store holds nothing yet.
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the store holds a table or index of this name.
    pub(super) fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// Whether this store holds everything another shape does, in the same words. Input: the
    /// other shape. Output: the answer.
    pub(super) fn holds(&self, other: &Self) -> bool {
        other
            .0
            .iter()
            .all(|(name, text)| self.0.get(name) == Some(text))
    }

    /// Whether every table and index that one of `known` names is written as one of them
    /// writes it. A name none of them has is left out. Input: the known shapes. Output: the
    /// answer.
    pub(super) fn is_written_as(&self, known: &[Self]) -> bool {
        self.0.iter().all(|(name, text)| {
            let mut texts = known
                .iter()
                .filter_map(|shape| shape.0.get(name))
                .peekable();
            texts.peek().is_none() || texts.any(|one| one == text)
        })
    }
}
