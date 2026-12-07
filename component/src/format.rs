//! The substance file: one `*.substances.toml` holds rows of the substance
//! table (`fluids_sim::substance`: substances, transitions, reactions) in the
//! simulation's authored integer units, under a format version.
//!
//! ```toml
//! version = 1
//!
//! [[substances]]
//! name = "water"
//! phase = "liquid"
//! density_g_m3 = 999_975
//! chezy = 40
//! diffusion_mm2_s = 0
//! heat_capacity_mj_kg_k = 4_181_300
//! energy_j_kg = 0
//!
//! [[transitions]]
//! name = "boil"
//! from = "water"
//! to = "water vapour"
//! when = { above = 373_124 }
//! ```
//!
//! The rows are `fluids_sim`'s own types, read and written through its `serde`
//! feature: this module adds the file around them (the version, the three
//! sections, errors that name the row) and owns no copy of a row.
//!
//! **Versions.** Every file states `version`. A file older than
//! [`FORMAT_VERSION`] is brought up to it in memory, one version at a time,
//! by [`MIGRATIONS`] (entry `i` takes version `i + 1` to `i + 2`), before its
//! rows are read; the file on disk changes only when someone saves it. A file
//! newer than this build, or without a version, is refused.

use fluids_sim::substance::Table;
use serde::de::DeserializeOwned;

/// What every substance file's name ends with.
pub const FILE_SUFFIX: &str = ".substances.toml";

/// The format this build reads and writes.
pub const FORMAT_VERSION: u32 = 1;

/// A step of the format: takes a document of one version to the next.
pub type Migration = fn(&mut toml::Table) -> Result<(), String>;

/// The steps from version 1 to [`FORMAT_VERSION`]: entry `i` takes version
/// `i + 1` to `i + 2`. Version 1 is the first, so there are none yet.
pub const MIGRATIONS: &[Migration] = &[];

const _: () = assert!(MIGRATIONS.len() + 1 == FORMAT_VERSION as usize);

/// Whether a path names a substance file (by its name, any case).
pub fn is_substance_file(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.len() > FILE_SUFFIX.len()
        && name.is_char_boundary(name.len() - FILE_SUFFIX.len())
        && name[name.len() - FILE_SUFFIX.len()..].eq_ignore_ascii_case(FILE_SUFFIX)
}

/// The three sections of a file, in the table's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Substance,
    Transition,
    Reaction,
}

impl RowKind {
    /// The section's key in the file.
    pub fn section(self) -> &'static str {
        match self {
            Self::Substance => "substances",
            Self::Transition => "transitions",
            Self::Reaction => "reactions",
        }
    }

    /// The row's kind as a person reads it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Substance => "substance",
            Self::Transition => "transition",
            Self::Reaction => "reaction",
        }
    }
}

/// Why a file could not be read into rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    /// Not TOML: the line (1-based, 0 when unknown) and the parser's message.
    Syntax { line: usize, message: String },
    /// No usable `version`.
    Version(String),
    /// A step of [`MIGRATIONS`] refused the document.
    Migration { from: u32, message: String },
    /// A key that is not `version` or a section, or a section that is not an
    /// array of tables.
    Key(String),
    /// A row whose fields do not read: its section, its position in the
    /// section (0-based), its `name` when it has one, and why.
    Row {
        kind: RowKind,
        index: usize,
        name: Option<String>,
        message: String,
    },
}

impl FormatError {
    /// The row the error is about, as the table's errors name rows: the row's
    /// name, else its position; `file` for an error about the whole file.
    pub fn row(&self) -> String {
        match self {
            Self::Row {
                kind,
                name: Some(name),
                ..
            } => format!("{} '{name}'", kind.label()),
            Self::Row { kind, index, .. } => format!("{} #{}", kind.label(), index + 1),
            _ => "file".to_owned(),
        }
    }

    /// Why, in one line.
    pub fn reason(&self) -> String {
        match self {
            Self::Syntax { line: 0, message } => format!("not a TOML document: {message}"),
            Self::Syntax { line, message } => {
                format!("not a TOML document (line {line}): {message}")
            }
            Self::Version(message) | Self::Key(message) => message.clone(),
            Self::Migration { from, message } => {
                format!(
                    "could not be brought from format version {from} to {}: {message}",
                    from + 1
                )
            }
            Self::Row { message, .. } => message.clone(),
        }
    }
}

/// Reads a substance file at the current format.
pub fn parse(text: &str) -> Result<Table, FormatError> {
    parse_with(text, FORMAT_VERSION, MIGRATIONS)
}

/// [`parse`] against a format version and its migrations: the seam the
/// format's own tests drive with a version this build does not have yet.
pub fn parse_with(
    text: &str,
    current: u32,
    migrations: &[Migration],
) -> Result<Table, FormatError> {
    let mut document: toml::Table = toml::from_str(text).map_err(|error| FormatError::Syntax {
        line: error.span().map_or(0, |span| {
            text[..span.start.min(text.len())].matches('\n').count() + 1
        }),
        message: error.message().trim().to_owned(),
    })?;
    let version = match document.remove("version") {
        None => {
            return Err(FormatError::Version(
                "no `version`: every substance file states its format version".into(),
            ));
        }
        Some(toml::Value::Integer(version)) => version,
        Some(other) => {
            return Err(FormatError::Version(format!(
                "`version` is {}, not an integer",
                other.type_str()
            )));
        }
    };
    if version > i64::from(current) {
        return Err(FormatError::Version(format!(
            "format version {version} is newer than this build reads ({current})"
        )));
    }
    if version < 1 {
        return Err(FormatError::Version(format!(
            "format version {version} does not exist (the first is 1)"
        )));
    }
    for from in version as u32..current {
        let step = migrations[from as usize - 1];
        step(&mut document).map_err(|message| FormatError::Migration { from, message })?;
    }
    rows(document)
}

/// The rows of a document at the current version.
fn rows(mut document: toml::Table) -> Result<Table, FormatError> {
    let table = Table {
        substances: section(&mut document, RowKind::Substance)?,
        transitions: section(&mut document, RowKind::Transition)?,
        reactions: section(&mut document, RowKind::Reaction)?,
    };
    if let Some(key) = document.keys().next() {
        return Err(FormatError::Key(format!(
            "unknown key `{key}`: a substance file holds `version`, `substances`, `transitions` and `reactions`"
        )));
    }
    Ok(table)
}

/// One section's rows, each read on its own so an error names its row.
fn section<T: DeserializeOwned>(
    document: &mut toml::Table,
    kind: RowKind,
) -> Result<Vec<T>, FormatError> {
    let items = match document.remove(kind.section()) {
        None => return Ok(Vec::new()),
        Some(toml::Value::Array(items)) => items,
        Some(other) => {
            return Err(FormatError::Key(format!(
                "`{}` is {}, not an array of tables",
                kind.section(),
                other.type_str()
            )));
        }
    };
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let name = item
                .get("name")
                .and_then(toml::Value::as_str)
                .map(str::to_owned);
            item.try_into::<T>().map_err(|error| FormatError::Row {
                kind,
                index,
                name,
                message: error.message().trim().to_owned(),
            })
        })
        .collect()
}

/// Writes rows as a substance file at the current format. Every integer is
/// written as it is held, so [`parse`] of the result gives the same rows.
pub fn write(table: &Table) -> String {
    let mut document = toml::Table::new();
    document.insert(
        "version".into(),
        toml::Value::Integer(i64::from(FORMAT_VERSION)),
    );
    // The rows hold only strings, integers, arrays and tables: serialising
    // them cannot fail.
    let rows = toml::Table::try_from(table).expect("substance rows serialise to TOML");
    document.extend(rows);
    toml::to_string(&document).expect("a TOML table serialises")
}
