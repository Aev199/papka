//! Prepared, non-mutating group rename preview. No file contents are read.
use crate::operations::{Action, OperationQueue, Plan, Receipt, validate_leaf_name};
use std::{collections::HashMap, fs, io, path::PathBuf};

#[derive(Clone, Debug)]
pub struct RenameEntry {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub error: Option<String>,
}

/// All outcomes for the current group, independent of the bounded journal panel.
pub struct RenameReport {
    pub total: usize,
    pub receipts: Vec<Receipt>,
    pub errors: Vec<String>,
}
impl RenameReport {
    pub fn from_results(results: Vec<(Plan, io::Result<Receipt>)>) -> Self {
        let mut report = Self {
            total: results.len(),
            receipts: Vec::new(),
            errors: Vec::new(),
        };
        for (plan, result) in results {
            match result {
                Ok(receipt) => report.receipts.push(receipt),
                Err(error) => report
                    .errors
                    .push(format!("{}: {error}", plan.source.display())),
            }
        }
        report
    }
}

#[derive(Clone, Debug)]
pub struct RenamePreview {
    pub entries: Vec<RenameEntry>,
    plans: Vec<Plan>,
}
impl RenamePreview {
    pub fn can_apply(&self) -> bool {
        !self.plans.is_empty() && self.entries.iter().all(|entry| entry.error.is_none())
    }
    pub fn into_queue(self) -> io::Result<OperationQueue> {
        if !self.can_apply() {
            return Err(io::Error::other(
                "Preview has errors or no changes; rename refused",
            ));
        }
        let mut queue = OperationQueue::default();
        for plan in self.plans {
            queue.submit(plan);
        }
        Ok(queue)
    }
}

enum Fragment {
    Literal(String),
    Stem,
    LowerStem,
    UpperStem,
    Extension,
    LowerExtension,
    UpperExtension,
    Number,
    NumberPadded(usize),
    Date,
    Replace { from: String, to: String },
}
#[cfg(windows)]
fn comparison_key(path: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().collect()
}
#[cfg(windows)]
fn same_name(a: &[u16], b: &[u16]) -> bool {
    use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
    // Explicit lengths, valid buffers, invariant ordinal Windows case handling.
    let result =
        unsafe { CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1) };
    // Refuse the group on comparison failure. Windows ordinal casing keeps
    // pairs such as Σ/ς apart while other tools and volumes fold them, so
    // Unicode case folding also counts as a collision (a rename never
    // replaces, so a false conflict only blocks the group).
    result == CSTR_EQUAL
        || result == 0
        || String::from_utf16_lossy(a).to_uppercase() == String::from_utf16_lossy(b).to_uppercase()
}
#[cfg(not(windows))]
fn comparison_key(path: &std::path::Path) -> String {
    path.to_string_lossy().to_uppercase()
}
#[cfg(not(windows))]
fn same_name(a: &str, b: &str) -> bool {
    a == b
}

fn parse(template: &str) -> io::Result<Vec<Fragment>> {
    let mut result = Vec::new();
    let mut rest = template;
    while !rest.is_empty() {
        let start = rest.find('{').unwrap_or(rest.len());
        let literal = &rest[..start];
        if literal.contains('}') {
            return Err(io::Error::other("Unmatched template brace"));
        }
        if !literal.is_empty() {
            result.push(Fragment::Literal(literal.into()));
        }
        if start == rest.len() {
            break;
        }
        let token = &rest[start + 1..];
        let end = token
            .find('}')
            .ok_or_else(|| io::Error::other("Unclosed template token"))?;
        let name = &token[..end];
        let fragment = match name {
            "stem" => Fragment::Stem,
            "lower" => Fragment::LowerStem,
            "upper" => Fragment::UpperStem,
            "ext" => Fragment::Extension,
            "ext:lower" => Fragment::LowerExtension,
            "ext:upper" => Fragment::UpperExtension,
            "n" => Fragment::Number,
            "date" => Fragment::Date,
            _ if name.starts_with("n:") => {
                let width_str = &name[2..];
                let width = width_str.parse::<usize>().ok()
                    .filter(|&w| (1..=8).contains(&w))
                    .ok_or_else(|| io::Error::other("Invalid padding width in {n:03}"))?;
                Fragment::NumberPadded(width)
            }
            _ if name.starts_with("replace:") => {
                let spec = &name["replace:".len()..];
                let (from, to) = spec.split_once('=')
                    .ok_or_else(|| io::Error::other("Use {replace:old=new} syntax"))?;
                if from.is_empty() {
                    return Err(io::Error::other("Search text in {replace:old=new} cannot be empty"));
                }
                Fragment::Replace { from: from.to_owned(), to: to.to_owned() }
            }
            _ => {
                return Err(io::Error::other(
                    "Use only {stem}, {lower}, {upper}, {ext}, {n}, {n:03}, {date} and {replace:old=new} template tokens",
                ));
            }
        };
        result.push(fragment);
        rest = &token[end + 1..];
    }
    Ok(result)
}

pub const MAX_GROUP: usize = 1000;

pub fn preview(paths: &[PathBuf], template: &str) -> io::Result<RenamePreview> {
    prepare_preview(paths.iter().map(|path| (path, None)), template)
}

/// Keep the rows selected at F2, not whichever files occupy their paths
/// after the next template edit. Call on a worker, like the path-only API.
pub fn preview_listed(listed: &[crate::browser::Entry], template: &str) -> io::Result<RenamePreview> {
    prepare_preview(listed.iter().map(|entry| (&entry.path, Some(entry))), template)
}

fn prepare_preview<'a>(
    sources: impl ExactSizeIterator<Item = (&'a PathBuf, Option<&'a crate::browser::Entry>)>,
    template: &str,
) -> io::Result<RenamePreview> {
    if sources.len() == 0 || sources.len() > MAX_GROUP {
        return Err(io::Error::other("Select between 1 and 1000 items"));
    }
    if template.encode_utf16().count() > 1024 {
        return Err(io::Error::other("Template exceeds 1024 UTF-16 units"));
    }
    let fragments = parse(template)?;
    let mut entries = Vec::new();
    let mut plans = Vec::new();
    for (index, (supplied, listed)) in sources.enumerate() {
        let mut source = supplied.clone();
        let mut destination = supplied.clone();
        let prepared = (|| {
            crate::folder_copy::reject_link(supplied)?;
            // Shown in the preview: no verbatim \\?\ prefix (Plan::prepare
            // canonicalizes again for the actual operation).
            source = crate::path_utils::normalize_extended_path(&crate::path_utils::canonical(supplied)?);
            let meta = fs::symlink_metadata(&source)?;
            let name = source
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| {
                    io::Error::other("Filename cannot be represented in the template")
                })?;
            let stem = if meta.is_dir() {
                name
            } else {
                source
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or(name)
            };
            let extension = if meta.is_dir() {
                String::new()
            } else {
                source
                    .extension()
                    .and_then(|name| name.to_str())
                    .map(|ext| format!(".{ext}"))
                    .unwrap_or_default()
            };
            let number = index + 1;
            let date_str = meta
                .modified()
                .ok()
                .map(chrono::DateTime::<chrono::Local>::from)
                .unwrap_or_else(chrono::Local::now)
                .format("%Y-%m-%d")
                .to_string();
            let mut new_name = String::new();
            for part in &fragments {
                match part {
                    Fragment::Literal(text) => new_name.push_str(text),
                    Fragment::Stem => new_name.push_str(stem),
                    Fragment::LowerStem => new_name.push_str(&stem.to_lowercase()),
                    Fragment::UpperStem => new_name.push_str(&stem.to_uppercase()),
                    Fragment::Extension => new_name.push_str(&extension),
                    Fragment::LowerExtension => new_name.push_str(&extension.to_lowercase()),
                    Fragment::UpperExtension => new_name.push_str(&extension.to_uppercase()),
                    Fragment::Number => new_name.push_str(&number.to_string()),
                    Fragment::NumberPadded(width) => {
                        new_name.push_str(&format!("{number:0width$}"));
                    }
                    Fragment::Date => new_name.push_str(&date_str),
                    Fragment::Replace { from, to } => new_name.push_str(&stem.replace(from, to)),
                }
            }
            destination = source.with_file_name(&new_name);
            validate_leaf_name(&new_name)?;
            if source == destination {
                return Ok(None);
            }
            if let Some(entry) = listed {
                return match Plan::prepare_listed_rename(entry, &destination)? {
                    Some(plan) => Ok(Some(plan)),
                    None => Err(io::Error::other("Group source changed since selection")),
                };
            }
            Plan::prepare(Action::Rename, &source, Some(&destination)).map(Some)
        })();
        let error = match prepared {
            Ok(Some(plan)) => {
                plans.push(plan);
                None
            }
            Ok(None) => None,
            Err(error) => Some(error.to_string()),
        };
        entries.push(RenameEntry {
            source,
            destination,
            error,
        });
    }
    let targets: Vec<_> = entries
        .iter()
        .map(|entry| comparison_key(&entry.destination))
        .collect();
    let mut sources: HashMap<PathBuf, usize> = HashMap::new();
    for index in 0..entries.len() {
        if let Some(previous) = sources.insert(entries[index].source.clone(), index) {
            entries[previous].error = Some("The same source appears more than once".into());
            entries[index].error = Some("The same source appears more than once".into());
        }
    }
    for a in 0..entries.len() {
        for b in a + 1..entries.len() {
            if same_name(&targets[a], &targets[b]) {
                entries[a].error = Some("Generated names collide".into());
                entries[b].error = Some("Generated names collide".into());
            }
            if entries[a].source.starts_with(&entries[b].source)
                || entries[b].source.starts_with(&entries[a].source)
            {
                entries[a].error =
                    Some("Parent and child cannot be renamed in the same group".into());
                entries[b].error =
                    Some("Parent and child cannot be renamed in the same group".into());
            }
        }
    }
    Ok(RenamePreview { entries, plans })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn editing_a_pattern_does_not_replace_the_listed_group() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("A.txt"), "original").unwrap();
        fs::write(temp.path().join("B.dwg"), "second").unwrap();
        let mut listing = crate::browser::scan_directory(temp.path(), 10).unwrap().entries;
        listing.sort_by(|a, b| b.name.cmp(&a.name));
        let first = preview_listed(&listing, "{n}-{stem}{ext}").unwrap();
        assert!(first.can_apply());
        assert!(first.entries[0].destination.ends_with("1-B.dwg"));
        fs::write(&listing[1].path, "now a different drawing").unwrap();
        let second = preview_listed(&listing, "РД-{n}{ext}").unwrap();
        assert!(second.entries[0].error.is_none());
        assert_eq!(second.entries[1].error.as_deref(), Some("Group source changed since selection"));
        assert!(second.into_queue().is_err());
        let fresh = crate::browser::scan_directory(temp.path(), 10).unwrap().entries;
        assert!(preview_listed(&fresh, "РД-{n}{ext}").unwrap().can_apply());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    }

    #[test]
    fn unicode_case_equivalent_destinations_block_the_group() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = [tmp.path().join("Σ.txt"), tmp.path().join("ς.log")];
        for path in &paths {
            fs::write(path, b"keep").unwrap();
        }
        let result = preview(&paths, "{stem}.renamed").unwrap();
        assert!(!result.can_apply());
        assert!(result.entries.iter().all(|entry| entry.error.is_some()));
    }

    #[test]
    fn batch_report_retains_every_failure_beyond_recent_panel_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        fs::write(&source, b"keep").unwrap();
        let plan =
            Plan::prepare(Action::Rename, &source, Some(&tmp.path().join("target"))).unwrap();
        let results = (0..100)
            .map(|index| {
                (
                    plan.clone(),
                    Err(io::Error::other(format!("failure {index}"))),
                )
            })
            .collect();
        let report = RenameReport::from_results(results);
        assert_eq!(report.total, 100);
        assert_eq!(report.errors.len(), 100);
        assert!(report.errors.last().unwrap().contains("failure 99"));
    }

    #[test]
    fn preview_numbered_unicode_files_keeps_literal_tokens_in_names() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("отчёт{n}.txt");
        let b = tmp.path().join("notes");
        fs::write(&a, b"keep").unwrap();
        fs::write(&b, b"keep").unwrap();
        let preview = preview(&[a.clone(), b.clone()], "{stem}-{n}{ext}").unwrap();
        assert!(preview.can_apply());
        // Listings show long folder names; the temp folder may come as 8.3.
        let dir = crate::path_utils::canonicalize_parent(&tmp.path().join("x"));
        let dir = dir.parent().unwrap();
        assert_eq!(preview.entries[0].destination, dir.join("отчёт{n}-1.txt"));
        assert_eq!(preview.entries[1].destination, dir.join("notes-2"));
        assert!(a.exists() && b.exists());
        assert!(!preview.entries[0].destination.exists());
    }

    #[test]
    fn preview_blocks_duplicate_occupied_and_invalid_names() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        assert!(
            !preview(&[a.clone(), b.clone()], "same")
                .unwrap()
                .can_apply()
        );
        assert!(!preview(&[a.clone()], "b").unwrap().can_apply());
        assert!(!preview(&[a.clone()], "CON").unwrap().can_apply());
        assert!(!preview(&[a.clone()], "../outside").unwrap().can_apply());
        assert!(preview(&[a.clone()], "{unknown}").is_err());
        assert!(preview(&[a.clone()], "{stem").is_err());
        assert!(!preview(&[a], "{stem}{ext}").unwrap().can_apply());
    }

    #[test]
    fn oversized_template_is_rejected_before_creating_preview_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a");
        fs::write(&path, b"data").unwrap();
        assert!(preview(&[path], &"x".repeat(1025)).is_err());
    }

    #[test]
    fn preview_blocks_case_equivalent_targets_and_parent_child_groups() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("folder");
        fs::create_dir(&dir).unwrap();
        let child = dir.join("file.txt");
        fs::write(&child, b"keep").unwrap();
        assert!(
            !preview(&[dir.clone(), child], "{stem}-new{ext}")
                .unwrap()
                .can_apply()
        );
        let a = tmp.path().join("alpha.txt");
        let b = tmp.path().join("ALPHA.log");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        assert!(!preview(&[a, b], "{stem}.renamed").unwrap().can_apply());
    }

    #[test]
    fn preview_rejects_over_limit_and_preserves_prepared_source_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        fs::write(&a, b"original").unwrap();
        assert!(preview(&vec![a.clone(); 1001], "{stem}-{n}").is_err());
        let preview = preview(&[a.clone()], "{stem}-{n}").unwrap();
        fs::write(&a, b"new work must survive").unwrap();
        let mut queue = preview.into_queue().unwrap();
        assert!(queue.run_all()[0].1.is_err());
        assert_eq!(fs::read(&a).unwrap(), b"new work must survive");
        assert!(!tmp.path().join("a-1").exists());
    }

    #[cfg(windows)]
    #[test]
    fn numbered_group_runs_audited_and_undo_restores_original_names() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        let preview = preview(&[a.clone(), b.clone()], "{stem}-{n}{ext}").unwrap();
        let journal =
            crate::operation_journal::OperationJournal::open(tmp.path().join("jobs.sqlite"))
                .unwrap();
        let mut queue = preview.into_queue().unwrap();
        let results = queue.run_all_audited(&crate::operations::CopyControl::default(), &journal);
        assert!(results.iter().all(|(_, result)| result.is_ok()));
        assert!(!a.exists() && !b.exists());
        for (_, result) in results.into_iter().rev() {
            queue
                .undo_completed_audited(&result.unwrap(), &journal)
                .unwrap();
        }
        assert_eq!(fs::read(a).unwrap(), b"a");
        assert_eq!(fs::read(b).unwrap(), b"b");
    }

    #[cfg(windows)]
    #[test]
    fn target_occupied_after_preview_is_never_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a.txt");
        fs::write(&a, b"original").unwrap();
        let preview = preview(&[a.clone()], "{stem}-{n}{ext}").unwrap();
        let destination = preview.entries[0].destination.clone();
        fs::write(&destination, b"external work").unwrap();
        let mut queue = preview.into_queue().unwrap();
        assert!(queue.run_all()[0].1.is_err());
        assert_eq!(fs::read(a).unwrap(), b"original");
        assert_eq!(fs::read(destination).unwrap(), b"external work");
    }

    #[test]
    fn extended_tokens_format_case_padding_date_and_replace() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("Draft_One.TXT");
        let b = tmp.path().join("Draft_Two.TXT");
        fs::write(&a, b"1").unwrap();
        fs::write(&b, b"2").unwrap();

        let padded = preview(&[a.clone(), b.clone()], "{n:03}_{lower}{ext:lower}").unwrap();
        assert_eq!(padded.entries[0].destination.file_name().unwrap(), "001_draft_one.txt");
        assert_eq!(padded.entries[1].destination.file_name().unwrap(), "002_draft_two.txt");

        let replaced = preview(&[a.clone()], "{replace:Draft=Final}{ext:upper}").unwrap();
        assert_eq!(replaced.entries[0].destination.file_name().unwrap(), "Final_One.TXT");

        let dated = preview(&[a.clone()], "{date}_{upper}{ext:lower}").unwrap();
        let name = dated.entries[0].destination.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.ends_with("_DRAFT_ONE.txt"), "got {name}");
        assert_eq!(name.as_bytes()[4], b'-');
        assert_eq!(name.as_bytes()[7], b'-');

        assert!(preview(&[a.clone()], "{n:0}").is_err());
        assert!(preview(&[a.clone()], "{n:99}").is_err());
        assert!(preview(&[a.clone()], "{replace:=new}").is_err());
        assert!(preview(&[a], "{replace:missing}").is_err());
    }
}
