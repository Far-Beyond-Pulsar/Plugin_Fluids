//! The substance table's problems as findings of the Problems panel
//! (`pulsar_findings`, Project tab): one error a problem, grouped by the file
//! it is in, opening that file.

use std::path::Path;

use pulsar_findings::{Action, Category, Finding, Location, Severity};

use crate::project::Problem;

/// What the panel groups a problem of the whole table under.
const TABLE_SUBJECT: &str = "Substance table";

/// The finding of one problem. Its key is what the problem is about (files,
/// row, reason), so it is stable across reloads and a dismissal holds.
pub fn finding(project_root: &Path, problem: &Problem) -> Finding {
    let title = format!("{}: {}", capitalised(&problem.row), problem.reason);
    let key = format!(
        "substances|{}|{}|{}",
        problem.files.join(","),
        problem.row,
        problem.reason
    );
    let mut detail = match problem.files.as_slice() {
        [] => String::new(),
        [file] => format!("In {file}. "),
        files => format!("In {}. ", files.join(" and ")),
    };
    detail.push_str(
        "The project's substance table is every *.substances.toml file in the project, in path order, compiled as one; \
         it is not used until every row is valid. The units and the rules are in the Fluids plugin's README.",
    );
    let mut finding = Finding::new(key, Category::Project, Severity::Error, title)
        .detail(detail)
        .subject(problem.files.first().map_or(TABLE_SUBJECT, String::as_str));
    if let Some(file) = problem.files.first() {
        finding = finding.location(Location::Asset(project_root.join(file)));
    }
    for file in &problem.files {
        let label = if problem.files.len() == 1 {
            "Open file".to_owned()
        } else {
            format!("Open {file}")
        };
        finding = finding.action(
            label,
            Action::OpenFile {
                path: project_root.join(file),
                line: 1,
                column: 1,
            },
        );
    }
    finding
}

/// Every problem's finding, in the problems' order.
pub fn findings(project_root: &Path, problems: &[Problem]) -> Vec<Finding> {
    problems
        .iter()
        .map(|problem| finding(project_root, problem))
        .collect()
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
