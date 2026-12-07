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
//! files is the compiler's `duplicate substance name`, reported against both
//! files. Every problem names the files and the row it is about.

use fluids_sim::substance::{Compiled, Table, TableError};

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

/// A compiler error with the files of the row it names.
///
/// The compiler names a row by its name (`water`, `boil`), a decay by its
/// substance's name and ` (decay)`, a substance without a name by its
/// position (`substance #3`), and a limit of the whole table as `table`. A
/// name is looked up among every row of every kind: rows of two kinds that
/// share a name are both named, which only lists one file too many.
fn problem(error: &TableError, rows: &Table, origins: &Origins, paths: &[String]) -> Problem {
    let mut files: Vec<usize> = Vec::new();
    let mut kinds: Vec<RowKind> = Vec::new();
    let mut found = |kind: RowKind, file: usize| {
        if !files.contains(&file) {
            files.push(file);
        }
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    };
    let row = if let Some(index) = error
        .row
        .strip_prefix("substance #")
        .and_then(|index| index.parse::<usize>().ok())
    {
        if let Some(&file) = origins.substances.get(index) {
            found(RowKind::Substance, file);
        }
        format!("substance #{} (unnamed)", index + 1)
    } else if let Some(name) = error.row.strip_suffix(" (decay)") {
        for (row, &file) in rows.substances.iter().zip(&origins.substances) {
            if row.name == name {
                found(RowKind::Substance, file);
            }
        }
        format!("decay of substance '{name}'")
    } else if error.row == "table" {
        "the whole table".to_owned()
    } else {
        let name = error.row.as_str();
        for (row, &file) in rows.substances.iter().zip(&origins.substances) {
            if row.name == name {
                found(RowKind::Substance, file);
            }
        }
        for (row, &file) in rows.transitions.iter().zip(&origins.transitions) {
            if row.name == name {
                found(RowKind::Transition, file);
            }
        }
        for (row, &file) in rows.reactions.iter().zip(&origins.reactions) {
            if row.name == name {
                found(RowKind::Reaction, file);
            }
        }
        match kinds.as_slice() {
            [kind] => format!("{} '{name}'", kind.label()),
            _ => format!("'{name}'"),
        }
    };
    files.sort_unstable();
    Problem {
        files: files.into_iter().map(|file| paths[file].clone()).collect(),
        row,
        reason: error.reason.clone(),
    }
}
