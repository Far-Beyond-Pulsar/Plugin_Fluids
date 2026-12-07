//! A project's substance table: the union of its substance files.
//!
//! The files are taken in sorted project-relative path order (byte order of
//! the path with `/` separators), each file's rows in the order the file
//! lists them, and the union is compiled once by `Table::compile`. A
//! substance's id is its position in that order, so adding a file can shift
//! the ids of substances whose files sort after it. Saved state therefore
//! never stores an id alone: it stores the substance names in id order and
//! remaps them on load (built with the service's persistence, phase f1 step
//! 5).
//!
//! A substance name is one row in the whole project: the same name in two
//! files is the compiler's `duplicate substance name`, one error referencing
//! every row that shares the name, reported against those rows' files. Every
//! problem names the files and the rows it is about, mapped from the
//! compiler's row references (`RowRef`), never from its text.

use fluids_sim::substance::{Compiled, RowRef, Table, TableError};

use crate::format::{self, RowKind};

/// One substance file's path (project-relative, `/` separators) and its text,
/// or why it could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubstanceFile {
    pub path: String,
    pub text: Result<String, String>,
}

impl SubstanceFile {
    /// A file that was read.
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: Ok(text.into()),
        }
    }
}

/// Something wrong with the table: the files it is in (none for a limit of
/// the whole table), the row, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub files: Vec<String>,
    pub row: String,
    pub reason: String,
}

/// The union of a project's substance files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectTable {
    /// The files, in the order their rows were taken.
    pub files: Vec<String>,
    /// Every row of every file read, in that order.
    pub rows: Table,
    /// The compiled table, when every file was read and every row is valid.
    pub compiled: Option<Compiled>,
    /// Everything wrong; empty exactly when `compiled` is there.
    pub problems: Vec<Problem>,
}

/// Where each row of the union came from: the index of its file.
#[derive(Default)]
struct Origins {
    substances: Vec<usize>,
    transitions: Vec<usize>,
    reactions: Vec<usize>,
}

impl ProjectTable {
    /// Reads, merges and compiles `files`. A file that could not be read, or
    /// whose rows do not read, is reported and leaves the table uncompiled:
    /// its rows are missing, so the compiler would report every row that
    /// names them as well.
    pub fn load(mut files: Vec<SubstanceFile>) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut rows = Table::default();
        let mut origins = Origins::default();
        let mut problems = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let parsed = match &file.text {
                Ok(text) => format::parse(text).map_err(|error| (error.row(), error.reason())),
                Err(why) => Err(("file".to_owned(), format!("could not be read: {why}"))),
            };
            match parsed {
                Ok(table) => {
                    origins
                        .substances
                        .extend(std::iter::repeat_n(index, table.substances.len()));
                    origins
                        .transitions
                        .extend(std::iter::repeat_n(index, table.transitions.len()));
                    origins
                        .reactions
                        .extend(std::iter::repeat_n(index, table.reactions.len()));
                    rows.substances.extend(table.substances);
                    rows.transitions.extend(table.transitions);
                    rows.reactions.extend(table.reactions);
                }
                Err((row, reason)) => problems.push(Problem {
                    files: vec![file.path.clone()],
                    row,
                    reason,
                }),
            }
        }
        let paths: Vec<String> = files.into_iter().map(|file| file.path).collect();
        let compiled = if problems.is_empty() {
            match rows.compile() {
                Ok(compiled) => Some(compiled),
                Err(errors) => {
                    problems.extend(
                        errors
                            .iter()
                            .map(|error| problem(error, &rows, &origins, &paths)),
                    );
                    None
                }
            }
        } else {
            None
        };
        Self {
            files: paths,
            rows,
            compiled,
            problems,
        }
    }
}

/// A compiler error with the files of the rows it references.
///
/// The compiler references each row by kind and position in the merged
/// lists ([`RowRef`]), so a row's file is its entry in `origins`; a limit
/// of the whole table references no row and names no file. The row is
/// named the way the format names rows: `substance 'water'`, `decay of
/// substance 'smoke'`, `transition #2 (unnamed)`; a cycle names each of
/// its rows.
fn problem(error: &TableError, rows: &Table, origins: &Origins, paths: &[String]) -> Problem {
    let mut files: Vec<usize> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for &at in &error.rows {
        let (file, name) = match at {
            RowRef::Substance(i) => (
                origins.substances[i],
                named(RowKind::Substance, i, &rows.substances[i].name),
            ),
            RowRef::Decay(i) => (
                origins.substances[i],
                format!(
                    "decay of {}",
                    named(RowKind::Substance, i, &rows.substances[i].name)
                ),
            ),
            RowRef::Transition(i) => (
                origins.transitions[i],
                named(RowKind::Transition, i, &rows.transitions[i].name),
            ),
            RowRef::Reaction(i) => (
                origins.reactions[i],
                named(RowKind::Reaction, i, &rows.reactions[i].name),
            ),
            RowRef::Table => {
                names.push("the whole table".to_owned());
                continue;
            }
        };
        if !files.contains(&file) {
            files.push(file);
        }
        if !names.contains(&name) {
            names.push(name);
        }
    }
    files.sort_unstable();
    Problem {
        files: files.into_iter().map(|file| paths[file].clone()).collect(),
        row: names.join(", "),
        reason: error.reason.clone(),
    }
}

/// A row by its name, else by its position in the merged list.
fn named(kind: RowKind, index: usize, name: &str) -> String {
    if name.is_empty() {
        format!("{} #{} (unnamed)", kind.label(), index + 1)
    } else {
        format!("{} '{name}'", kind.label())
    }
}
