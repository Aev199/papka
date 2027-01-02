//! Explorer-like ordering: folders first, natural ("file2" < "file10"),
//! case-insensitive names, optional sort column.

use std::cmp::Ordering;

use crate::browser::Entry;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SortKey {
    #[default]
    Name,
    Modified,
    Kind,
    Size,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SortSpec {
    pub key: SortKey,
    pub descending: bool,
}

impl SortSpec {
    /// Clicking the active column header flips direction; another header
    /// switches to it in ascending order.
    pub fn toggled(self, key: SortKey) -> SortSpec {
        if self.key == key {
            SortSpec { key, descending: !self.descending }
        } else {
            SortSpec { key, descending: false }
        }
    }
}

pub fn compare_entries(a: &Entry, b: &Entry, spec: SortSpec) -> Ordering {
    compare_with_sizes(a, b, spec, &|entry: &Entry| Some(entry.size))
}

/// As `compare_entries`; `size` gives a folder's measured size (files keep
/// their own). Folders stay on top; equal keys keep names A→Я in either
/// direction, so unmeasured folders do not flip to reverse order.
pub fn compare_with_sizes(a: &Entry, b: &Entry, spec: SortSpec, size: &dyn Fn(&Entry) -> Option<u64>) -> Ordering {
    b.is_directory.cmp(&a.is_directory).then_with(|| {
        if spec.key == SortKey::Name {
            let ordering = natural_cmp(&a.name, &b.name).then_with(|| a.path.cmp(&b.path));
            return if spec.descending { ordering.reverse() } else { ordering };
        }
        let by_key = match spec.key {
            SortKey::Name => Ordering::Equal,
            // Unmeasured folders go after measured ones in either direction.
            SortKey::Size => match (size(a), size(b)) {
                (Some(x), Some(y)) => if spec.descending { y.cmp(&x) } else { x.cmp(&y) },
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
            SortKey::Modified => { let o = a.modified.cmp(&b.modified); if spec.descending { o.reverse() } else { o } }
            SortKey::Kind => { let o = a.extension().cmp(&b.extension()); if spec.descending { o.reverse() } else { o } }
        };
        by_key.then_with(|| natural_cmp(&a.name, &b.name)).then_with(|| a.path.cmp(&b.path))
    })
}

/// Indices of `entries` in display order. Listings stay shared and
/// unsorted copies are never made.
pub fn sorted_indices(entries: &[Entry], spec: SortSpec) -> Vec<usize> {
    sorted_indices_with(entries, spec, &|entry: &Entry| Some(entry.size))
}

pub fn sorted_indices_with(entries: &[Entry], spec: SortSpec, size: &dyn Fn(&Entry) -> Option<u64>) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..entries.len()).collect();
    if spec.key == SortKey::Name && !spec.descending
        && entries.windows(2).all(|w| compare_with_sizes(&w[0], &w[1], spec, size) != Ordering::Greater)
    {
        return indices;
    }
    match spec.key {
        SortKey::Kind => {
            let exts: Vec<Option<String>> = entries.iter().map(Entry::extension).collect();
            indices.sort_unstable_by(|&a, &b| {
                let ea = &entries[a];
                let eb = &entries[b];
                eb.is_directory.cmp(&ea.is_directory).then_with(|| {
                    let o = exts[a].cmp(&exts[b]);
                    let o = if spec.descending { o.reverse() } else { o };
                    o.then_with(|| natural_cmp(&ea.name, &eb.name)).then_with(|| ea.path.cmp(&eb.path))
                })
            });
        }
        SortKey::Size => {
            let sizes: Vec<Option<u64>> = entries.iter().map(size).collect();
            indices.sort_unstable_by(|&a, &b| {
                let ea = &entries[a];
                let eb = &entries[b];
                eb.is_directory.cmp(&ea.is_directory).then_with(|| {
                    let o = match (sizes[a], sizes[b]) {
                        (Some(x), Some(y)) => if spec.descending { y.cmp(&x) } else { x.cmp(&y) },
                        (Some(_), None) => Ordering::Less,
                        (None, Some(_)) => Ordering::Greater,
                        (None, None) => Ordering::Equal,
                    };
                    o.then_with(|| natural_cmp(&ea.name, &eb.name)).then_with(|| ea.path.cmp(&eb.path))
                })
            });
        }
        SortKey::Name | SortKey::Modified => {
            indices.sort_unstable_by(|&a, &b| compare_with_sizes(&entries[a], &entries[b], spec, size));
        }
    }
    indices
}

/// Case-insensitive comparison that orders digit runs by numeric value.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a, b);
    while !left.is_empty() && !right.is_empty() {
        let (ca, cb) = (left.as_bytes()[0], right.as_bytes()[0]);
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            // Compare borrowed runs. No allocation or integer overflow even
            // for long identifiers with many leading zeroes.
            let da = digit_run(&mut left);
            let db = digit_run(&mut right);
            let ta = da.trim_start_matches('0');
            let tb = db.trim_start_matches('0');
            let ordering = ta.len().cmp(&tb.len())
                .then_with(|| ta.cmp(tb))
                .then_with(|| da.len().cmp(&db.len()));
            if ordering != Ordering::Equal { return ordering; }
        } else if ca < 0x80 && cb < 0x80 {
            let ordering = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
            if ordering != Ordering::Equal { return ordering; }
            left = &left[1..];
            right = &right[1..];
        } else {
            let ca = left.chars().next().unwrap();
            let cb = right.chars().next().unwrap();
            if ca != cb {
                let ordering = ca.to_lowercase().cmp(cb.to_lowercase());
                if ordering != Ordering::Equal { return ordering; }
            }
            left = &left[ca.len_utf8()..];
            right = &right[cb.len_utf8()..];
        }
    }
    left.len().cmp(&right.len()).then_with(|| a.cmp(b))
}

fn digit_run<'a>(rest: &mut &'a str) -> &'a str {
    let n = rest.as_bytes().iter().take_while(|c| c.is_ascii_digit()).count();
    let (digits, tail) = rest.split_at(n);
    *rest = tail;
    digits
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    fn entry(name: &str, dir: bool, size: u64, age: u64) -> Entry {
        Entry {
            name: name.into(),
            path: PathBuf::from(name),
            is_directory: dir,
            is_symlink: false, origin: None,
            hidden: false,
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(age)),
        }
    }

    #[test]
    fn natural_order() {
        let mut names = vec!["file10", "File2", "file1", "file02", "apple", "Банан", "абрикос"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["apple", "file1", "File2", "file02", "file10", "абрикос", "Банан"]);
    }

    #[test]
    fn numeric_runs_keep_unicode_and_leading_zero_order() {
        for (a, b) in [("РД-2.9", "рд-2.10"), ("Ф0", "Ф00"), ("01a", "001a"),
                       ("A9", "a10"), ("abc", "abc0"), ("💾2", "💾10"),
                       ("99999999999999999999999", "100000000000000000000000")] {
            assert_eq!(natural_cmp(a, b), Ordering::Less, "{a} / {b}");
            assert_eq!(natural_cmp(b, a), Ordering::Greater);
        }
        assert_eq!(natural_cmp("А1", "а1"), "А1".cmp("а1"));
    }

    #[test]
    fn folders_stay_first_in_every_order() {
        let entries = vec![
            entry("small.txt", false, 1, 3),
            entry("dir", true, 0, 1),
            entry("big.bin", false, 100, 2),
        ];
        let names = |spec| sorted_indices(&entries, spec).into_iter()
            .map(|i| entries[i].name.as_str()).collect::<Vec<_>>();
        assert_eq!(names(SortSpec { key: SortKey::Size, descending: true }), ["dir", "big.bin", "small.txt"]);
        assert_eq!(names(SortSpec { key: SortKey::Modified, descending: false }), ["dir", "big.bin", "small.txt"]);
        assert_eq!(names(SortSpec { key: SortKey::Name, descending: true }), ["dir", "small.txt", "big.bin"]);
        assert_eq!(names(SortSpec { key: SortKey::Kind, descending: false }), ["dir", "big.bin", "small.txt"]);
    }

    #[test]
    fn measured_folder_sizes_sort_and_ties_keep_names_ascending() {
        let entries = vec![
            entry("Оценка", true, 0, 1),
            entry("Лира", true, 0, 1),
            entry("Сваи", true, 0, 1),
            entry("b.pdf", false, 5, 1),
            entry("a.pdf", false, 5, 1),
        ];
        let sizes = |e: &Entry| match e.name.as_str() { "Оценка" => Some(7), "Сваи" => Some(122), "Лира" => None, _ => Some(e.size) };
        let names = |descending| sorted_indices_with(&entries, SortSpec { key: SortKey::Size, descending }, &sizes)
            .into_iter().map(|i| entries[i].name.as_str()).collect::<Vec<_>>();
        assert_eq!(names(true), ["Сваи", "Оценка", "Лира", "a.pdf", "b.pdf"]);
        assert_eq!(names(false), ["Оценка", "Сваи", "Лира", "a.pdf", "b.pdf"]);
    }

    #[test]
    fn identical_names_have_a_deterministic_path_tie_breaker() {
        let mut a = entry("report.pdf", false, 42, 3);
        a.path = "a/report.pdf".into();
        let mut b = a.clone();
        b.path = "b/report.pdf".into();
        for key in [SortKey::Name, SortKey::Modified, SortKey::Kind, SortKey::Size] {
            for descending in [false, true] {
                let spec = SortSpec { key, descending };
                let expected = if key == SortKey::Name && descending { &b.path } else { &a.path };
                for entries in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]] {
                    assert_eq!(&entries[sorted_indices(&entries, spec)[0]].path, expected);
                }
            }
        }
    }

    #[test]
    fn toggling() {
        let spec = SortSpec::default();
        assert_eq!(spec.toggled(SortKey::Name), SortSpec { key: SortKey::Name, descending: true });
        assert_eq!(spec.toggled(SortKey::Size), SortSpec { key: SortKey::Size, descending: false });
    }

    #[test]
    fn optimized_sorting_matches_reference_comparator_and_natural_cmp() {
        let entries = vec![
            entry("file10.txt", false, 50, 2),
            entry("file2.PDF", false, 10, 5),
            entry("Файл2.docx", false, 50, 1),
            entry("файл10.docx", false, 100, 4),
            entry("Alpha", true, 0, 3),
            entry("beta2", true, 0, 1),
            entry("Beta10", true, 0, 2),
            entry("noext", false, 5, 6),
        ];
        let sizes = |e: &Entry| match e.name.as_str() {
            "Alpha" => Some(40),
            "beta2" => None,
            "Beta10" => Some(10),
            _ => Some(e.size),
        };
        for key in [SortKey::Name, SortKey::Modified, SortKey::Kind, SortKey::Size] {
            for descending in [false, true] {
                let spec = SortSpec { key, descending };
                let got = sorted_indices_with(&entries, spec, &sizes);
                let mut expected: Vec<usize> = (0..entries.len()).collect();
                expected.sort_by(|&a, &b| compare_with_sizes(&entries[a], &entries[b], spec, &sizes));
                assert_eq!(got, expected, "mismatch for {spec:?}");
            }
        }
        assert_eq!(natural_cmp("abc2", "ABC10"), Ordering::Less);
        assert_eq!(natural_cmp("Отчёт2", "отчёт10"), Ordering::Less);
    }
}
