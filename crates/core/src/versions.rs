//! Versions kept as separate files: `Отчёт_v_1_6.docx` is version 1.6 of
//! `Отчёт.docx`. A new version is a new file, so the history of a document
//! is the history of its whole family. Only names and metadata are read.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A file name split into the document it belongs to and its version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// Name without the version suffix and extension, e.g. `Отчёт`.
    pub base: String,
    /// `[1, 6]` for `_v_1_6`; empty for the unversioned original.
    pub number: Vec<u32>,
    /// Extension without the dot, e.g. `docx`; empty if none.
    pub extension: String,
    /// How the version reads when it is not a plain number (`B`,
    /// `28.10.2026`); empty for numbers.
    pub tag: String,
}

impl Version {
    /// `1.6`, or an empty string for the original.
    pub fn label(&self) -> String {
        if !self.tag.is_empty() { return self.tag.clone(); }
        self.number.iter().map(u32::to_string).collect::<Vec<_>>().join(".")
    }

    /// Files with equal keys are versions of one document (Windows names
    /// ignore case).
    fn key(&self) -> (String, String) {
        (self.base.to_lowercase(), self.extension.to_lowercase())
    }
}

const MARKERS: [&str; 6] = ["ver", "v", "вер", "в", "rev", "r"];

fn is_separator(c: char) -> bool {
    matches!(c, '_' | '-' | '.' | ' ')
}

/// Version suffix at the end of a stem: a separator, a marker (`v`, `ver`,
/// `в`, `rev`, any case), an optional separator, then numbers joined by
/// `_`, `.` or `-`: `_v_1_6`, ` v1.6`, `-ver2`, `_в1_2`.
fn split_stem(stem: &str) -> Option<(String, Vec<u32>)> {
    if !stem.as_bytes().last().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let chars: Vec<char> = stem.chars().collect();
    let mut end = chars.len();
    let mut number = Vec::new();
    loop {
        let start = (0..end).rev().take_while(|&i| chars[i].is_ascii_digit()).last()?;
        let group: String = chars[start..end].iter().collect();
        number.push(group.parse::<u32>().ok()?);
        end = start;
        // Another group only if a separator and digits precede it.
        if end >= 2 && matches!(chars[end - 1], '_' | '.' | '-') && chars[end - 2].is_ascii_digit() {
            end -= 1;
            continue;
        }
        break;
    }
    if number.len() > 4 {
        return None;
    }
    number.reverse();
    if end > 0 && is_separator(chars[end - 1]) {
        end -= 1;
    }
    // The marker must start a word: `Planv2` and `Server2` are not versions.
    let marker_start = MARKERS.iter().find_map(|marker| {
        let len = marker.chars().count();
        let start = end.checked_sub(len)?;
        let word: String = chars[start..end].iter().flat_map(|c| c.to_lowercase()).collect();
        (word == *marker && start >= 2 && is_separator(chars[start - 1])).then_some(start)
    })?;
    let base: String = chars[..marker_start - 1].iter().collect();
    let base = base.trim_end_matches(is_separator).to_owned();
    (!base.is_empty()).then_some((base, number))
}

/// Splits a file name into document and version; an unversioned name is
/// the original (empty number) of its own family. The user's templates
/// (see `set_rules`) are tried first, then the built-in `_v_1_6` family.
pub fn parse(name: &str) -> Version {
    parse_with(&RULES.read().unwrap_or_else(|poisoned| poisoned.into_inner()), name)
}

fn parse_with(rules: &Rules, name: &str) -> Version {
    let path = Path::new(name);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let extension = path.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // `Отчёт_v1.6` without an extension: `.6` is the version, not a type.
    let candidates: &[(&str, &str)] = if !extension.is_empty() && extension.chars().all(|c| c.is_ascii_digit()) {
        &[(name, ""), (&stem, &extension)]
    } else {
        &[(&stem, &extension)]
    };
    for &(stem, extension) in candidates {
        for template in &rules.templates {
            if let Some((base, number, tag)) = template.split(stem) {
                return Version { base, number, extension: extension.to_owned(), tag };
            }
        }
        if rules.builtin {
            if let Some((base, number)) = split_stem(stem) {
                return Version { base, number, extension: extension.to_owned(), tag: String::new() };
            }
        }
    }
    Version { base: stem, number: Vec::new(), extension, tag: String::new() }
}

/// Which suffixes mark versions: the built-in ones and the user's own.
pub struct Rules {
    pub builtin: bool,
    templates: Vec<Template>,
}

static RULES: std::sync::RwLock<Rules> = std::sync::RwLock::new(Rules { builtin: true, templates: Vec::new() });

/// Sets the version rules for the whole program. `templates` are what
/// follows the document's name, with `{N}` a number (`2`, `1.6`, `1_6`),
/// `{A}` a letter (`A`, `Б`) and `{дата}` a date; `_ - . ` and space match
/// one another. Returns the templates that could not be read.
pub fn set_rules(builtin: bool, templates: &[String]) -> Vec<String> {
    let (rules, errors) = Rules::new(builtin, templates);
    *RULES.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = rules;
    errors
}

impl Rules {
    fn new(builtin: bool, templates: &[String]) -> (Self, Vec<String>) {
        let mut parsed = Vec::new();
        let mut errors = Vec::new();
        for text in templates.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
            match Template::compile(text) {
                Some(template) => parsed.push(template),
                None => errors.push(text.to_owned()),
            }
        }
        (Self { builtin, templates: parsed }, errors)
    }
}

/// Templates as saved: one string, `;` between them.
pub fn split_templates(text: &str) -> Vec<String> {
    text.split(';').map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect()
}

#[derive(Clone, Debug, PartialEq)]
enum Token { Text(Vec<char>), Number, Letter, Date }

#[derive(Clone, Debug)]
struct Template(Vec<Token>);

impl Template {
    /// `None` without exactly one version token or with an unknown `{…}`.
    fn compile(text: &str) -> Option<Self> {
        let mut tokens = Vec::new();
        let mut literal = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('{') {
                let end = after.find('}')?;
                let token = match after[..end].trim().to_lowercase().as_str() {
                    "n" | "н" | "номер" => Token::Number,
                    "a" | "а" | "буква" => Token::Letter,
                    "дата" | "date" => Token::Date,
                    _ => return None,
                };
                if !literal.is_empty() { tokens.push(Token::Text(std::mem::take(&mut literal))); }
                tokens.push(token);
                rest = &after[end + 1..];
            } else {
                let c = rest.chars().next()?;
                literal.extend(c.to_lowercase());
                rest = &rest[c.len_utf8()..];
            }
        }
        if !literal.is_empty() { tokens.push(Token::Text(literal)); }
        let versions = tokens.iter().filter(|t| !matches!(t, Token::Text(_))).count();
        (versions == 1).then_some(Self(tokens))
    }

    /// The shortest suffix of `stem` this template matches: the document
    /// name before it, the version's sort key and, for letters and dates,
    /// how it reads.
    fn split(&self, stem: &str) -> Option<(String, Vec<u32>, String)> {
        let chars: Vec<char> = stem.chars().collect();
        for start in (1..chars.len()).rev() {
            if let Some((number, tag)) = matches(&self.0, &chars[start..]) {
                let base: String = chars[..start].iter().collect();
                let base = base.trim_end_matches(is_separator).to_owned();
                if !base.is_empty() { return Some((base, number, tag)); }
            }
        }
        None
    }
}

/// Matches all of `text` against `tokens`.
fn matches(tokens: &[Token], text: &[char]) -> Option<(Vec<u32>, String)> {
    let Some((token, rest)) = tokens.split_first() else {
        return text.is_empty().then(|| (Vec::new(), String::new()));
    };
    // `_rev{A}` also reads `_rev.B`: a separator may stand before the version.
    if !matches!(token, Token::Text(_)) && text.first().is_some_and(|&c| is_separator(c)) {
        if let Some(found) = matches_version(token, rest, &text[1..]) { return Some(found); }
    }
    match token {
        Token::Text(_) => {}
        _ => return matches_version(token, rest, text),
    }
    match token {
        Token::Text(literal) => {
            if text.len() < literal.len() { return None; }
            let same = literal.iter().zip(text).all(|(&want, &got)| {
                (is_separator(want) && is_separator(got)) || got.to_lowercase().eq(std::iter::once(want))
            });
            if same { matches(rest, &text[literal.len()..]) } else { None }
        }
        _ => None,
    }
}

fn matches_version(token: &Token, rest: &[Token], text: &[char]) -> Option<(Vec<u32>, String)> {
    match token {
        Token::Text(_) => None,
        Token::Number => {
            // Digit groups joined by `_ . -`, longest first.
            let mut ends = Vec::new();
            let mut i = 0;
            let mut groups = 0;
            while i < text.len() && text[i].is_ascii_digit() {
                while i < text.len() && text[i].is_ascii_digit() { i += 1; }
                groups += 1;
                ends.push(i);
                if groups == 4 || i + 1 >= text.len() || !matches!(text[i], '_' | '.' | '-') || !text[i + 1].is_ascii_digit() { break; }
                i += 1;
            }
            for &end in ends.iter().rev() {
                if matches(rest, &text[end..]).is_some() {
                    let number = text[..end].iter().collect::<String>()
                        .split(['_', '.', '-']).map(|g| g.parse::<u32>().ok()).collect::<Option<Vec<_>>>()?;
                    return Some((number, String::new()));
                }
            }
            None
        }
        Token::Letter => {
            let c = *text.first()?;
            let upper = c.to_uppercase().next()?;
            let index = if upper.is_ascii_uppercase() { upper as u32 - 'A' as u32 + 1 }
                else if ('А'..='Я').contains(&upper) { upper as u32 - 'А' as u32 + 1 }
                else if upper == 'Ё' { 7 }
                else { return None };
            matches(rest, &text[1..]).map(|_| (vec![index], upper.to_string()))
        }
        Token::Date => {
            // 2026-10-28, 2026.10.28, 20261028, 28.10.2026, 28-10-2026.
            for len in [10, 8] {
                if text.len() < len { continue; }
                let piece: String = text[..len].iter().collect();
                if let Some(ymd) = read_date(&piece) {
                    if matches(rest, &text[len..]).is_some() {
                        return Some((ymd.to_vec(), format!("{:02}.{:02}.{}", ymd[2], ymd[1], ymd[0])));
                    }
                }
            }
            None
        }
    }
}

fn read_date(text: &str) -> Option<[u32; 3]> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let separators: Vec<char> = text.chars().filter(|c| !c.is_ascii_digit()).collect();
    if digits.len() != 8 || !separators.iter().all(|&c| matches!(c, '-' | '.' | '_')) { return None; }
    let number = |range: std::ops::Range<usize>| digits[range].parse::<u32>().ok();
    let year_first = text.len() == 8 || text.chars().nth(4).is_some_and(|c| !c.is_ascii_digit());
    let [y, m, d] = if year_first { [number(0..4)?, number(4..6)?, number(6..8)?] } else { [number(4..8)?, number(2..4)?, number(0..2)?] };
    ((1900..=2200).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d)).then_some([y, m, d])
}

/// Whether `name` carries a version suffix.
pub fn is_versioned(name: &str) -> bool {
    !parse(name).number.is_empty()
}

#[derive(Clone, Debug)]
pub struct Member {
    pub path: PathBuf,
    pub version: Version,
    pub modified: Option<SystemTime>,
    pub size: u64,
}

/// Folders with more entries are not scanned for versions.
const SCAN_LIMIT: usize = 20_000;

/// Reuse the panel snapshot instead of walking a share on every selection.
pub fn listed_family(path: &Path, listing: &crate::browser::Listing) -> Vec<Member> {
    if listing.truncated || listing.entries.len() > SCAN_LIMIT { return Vec::new(); }
    let Some(name) = path.file_name() else { return Vec::new() };
    let key = parse(&name.to_string_lossy()).key();
    let mut members = Vec::new();
    for entry in &listing.entries {
        if entry.is_directory || entry.is_symlink { continue; }
        let version = parse(&entry.name);
        if version.key() == key {
            members.push(Member { path: entry.path.clone(), version, modified: entry.modified, size: entry.size });
        }
    }
    if members.len() < 2 { return Vec::new(); }
    members.sort_by(|a,b| b.version.number.cmp(&a.version.number).then_with(|| a.path.cmp(&b.path)));
    members
}

/// All versions of the document `path` belongs to that exist in its folder,
/// newest version first. Empty when the document has a single file.
pub fn family(path: &Path) -> io::Result<Vec<Member>> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(Vec::new());
    };
    let key = parse(&name.to_string_lossy()).key();
    let mut members = Vec::new();
    for (scanned, entry) in fs::read_dir(folder)?.enumerate() {
        if scanned >= SCAN_LIMIT {
            return Ok(Vec::new());
        }
        let Ok(entry) = entry else { continue };
        let version = parse(&entry.file_name().to_string_lossy());
        if version.key() != key {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        members.push(Member { path: entry.path(), version, modified: meta.modified().ok(), size: meta.len() });
    }
    if members.len() < 2 {
        return Ok(Vec::new());
    }
    members.sort_by(|a, b| b.version.number.cmp(&a.version.number).then_with(|| a.path.cmp(&b.path)));
    Ok(members)
}

/// The highest existing version below `path`'s own one.
pub fn previous(path: &Path) -> io::Result<Option<Member>> {
    let Some(name) = path.file_name() else { return Ok(None) };
    let own = parse(&name.to_string_lossy()).number;
    Ok(family(path)?.into_iter().find(|member| member.version.number < own))
}

/// Whether two paths in the same folder are versions of one document.
pub fn same_document(a: &Path, b: &Path) -> bool {
    let name = |path: &Path| path.file_name().map(|n| parse(&n.to_string_lossy()).key());
    a.parent() == b.parent() && name(a).is_some() && name(a) == name(b)
}

/// A row's place in a stack of versions in a folder listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stacked {
    /// The newest version, shown for the whole family.
    Head { key: String, label: String, others: usize, expanded: bool },
    /// An older version, shown under the head when the stack is open.
    Member { key: String, label: String },
}

/// The family a parsed version belongs to, for `stack`'s `expanded` lookups.
fn family_key_from(version: &Version) -> String {
    let (base, extension) = version.key();
    format!("{base}\u{0}{extension}")
}

/// The family a file name belongs to, for `stack`'s `expanded` lookups.
pub fn family_key(name: &str) -> String {
    family_key_from(&parse(name))
}

/// "v1.6", or "исходный" for the unversioned original.
pub fn short_label(version: &Version) -> String {
    if version.number.is_empty() { "исходный".to_owned() }
    else if !version.tag.is_empty() { version.tag.clone() }
    else { format!("v{}", version.label()) }
}

/// Collapses versions of one document (`Отчёт.docx`, `Отчёт_v_1_5.docx`,
/// `Отчёт_v_1_6.docx`) into one row: the newest version stays where it
/// sorts, the others follow it only when its family is `expanded`.
/// `rows` are listing indices in display order; `name_of` gives a file's
/// name, or None for folders. Returns the new order and each stacked row.
pub fn stack(
    rows: &[usize],
    name_of: &dyn Fn(usize) -> Option<String>,
    expanded: &dyn Fn(&str) -> bool,
) -> (Vec<usize>, std::collections::HashMap<usize, Stacked>) {
    stack_preserving(rows, name_of, expanded, |_,_| false)
}

/// An automatic regroup (e.g. after clearing a filter) may reveal a newer
/// revision. Ask about older rows *in the filtered set* before hiding them.
/// The first retained row opens that family, never an unrelated one.
pub fn stack_preserving(
    rows: &[usize],
    name_of: &dyn Fn(usize) -> Option<String>,
    expanded: &dyn Fn(&str) -> bool,
    mut retain: impl FnMut(&str, usize) -> bool,
) -> (Vec<usize>, std::collections::HashMap<usize, Stacked>) {
    use std::collections::HashMap;
    let rules = RULES.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut families: HashMap<String, Vec<(usize, Version)>> = HashMap::new();
    let mut row_keys: Vec<Option<String>> = Vec::with_capacity(rows.len());
    for &row in rows {
        if let Some(name) = name_of(row) {
            let version = parse_with(&rules, &name);
            let key = family_key_from(&version);
            families.entry(key.clone()).or_default().push((row, version));
            row_keys.push(Some(key));
        } else {
            row_keys.push(None);
        }
    }
    drop(rules);
    // Only real version families: two files or more, at least one numbered.
    families.retain(|_, members| members.len() >= 2 && members.iter().any(|(_, version)| !version.number.is_empty()));
    for members in families.values_mut() {
        members.sort_by(|a, b| b.1.number.cmp(&a.1.number).then_with(|| a.0.cmp(&b.0)));
    }
    let mut order = Vec::with_capacity(rows.len());
    let mut roles = HashMap::new();
    for (&row, key) in rows.iter().zip(row_keys.into_iter()) {
        let Some(key) = key else { order.push(row); continue };
        let Some(members) = families.get(&key) else { order.push(row); continue };
        if members[0].0 != row { continue; }
        let open = expanded(&key) || members[1..].iter().any(|(row,_)| retain(&key,*row));
        roles.insert(row, Stacked::Head { key: key.clone(), label: short_label(&members[0].1), others: members.len() - 1, expanded: open });
        order.push(row);
        if open {
            for (member, version) in &members[1..] {
                roles.insert(*member, Stacked::Member { key: key.clone(), label: short_label(version) });
                order.push(*member);
            }
        }
    }
    (order, roles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_collapse_under_the_newest_and_open_on_demand() {
        let names = ["Акт.pdf", "Отчёт.docx", "Отчёт_v_1_2.docx", "Отчёт_v_1_10.docx", "Папка", "Расчёт.lir", "Расчёт_v2.lir"];
        let name_of = |row: usize| (names[row] != "Папка").then(|| names[row].to_string());
        let rows: Vec<usize> = (0..names.len()).collect();
        let (order, roles) = stack(&rows, &name_of, &|_| false);
        let shown: Vec<&str> = order.iter().map(|&row| names[row]).collect();
        assert_eq!(shown, ["Акт.pdf", "Отчёт_v_1_10.docx", "Папка", "Расчёт_v2.lir"]);
        assert_eq!(roles[&3], Stacked::Head { key: family_key("Отчёт.docx"), label: "v1.10".into(), others: 2, expanded: false });
        let open = family_key("Отчёт.docx");
        let (order, roles) = stack(&rows, &name_of, &|key| key == open);
        let shown: Vec<&str> = order.iter().map(|&row| names[row]).collect();
        assert_eq!(shown, ["Акт.pdf", "Отчёт_v_1_10.docx", "Отчёт_v_1_2.docx", "Отчёт.docx", "Папка", "Расчёт_v2.lir"]);
        assert_eq!(roles[&1], Stacked::Member { key: open.clone(), label: "исходный".into() });
    }

    #[test]
    fn retaining_a_member_never_overrides_a_filter_or_unfolds_a_selected_head() {
        let names = ["A_v1.dwg", "A_v2.dwg", "A_v3.dwg", "B_v1.dwg", "B_v2.dwg"];
        let name_of = |row: usize| Some(names[row].to_owned());
        let (order, roles) = stack_preserving(&[1,2,3,4], &name_of, &|_| false,
            |_,row| [0,1,4].contains(&row));
        assert_eq!(order, [2,1,4]);
        assert!(matches!(roles[&2], Stacked::Head { expanded:true, .. }));
        assert!(matches!(roles[&4], Stacked::Head { expanded:false, .. }));
    }

    #[test]
    fn plain_files_with_one_name_are_not_stacked() {
        let names = ["План.dwg", "План.pdf", "Схема_v1.dwg"];
        let name_of = |row: usize| Some(names[row].to_string());
        let (order, roles) = stack(&[0, 1, 2], &name_of, &|_| false);
        assert_eq!(order, [0, 1, 2]);
        assert!(roles.is_empty());
    }

    fn v(name: &str) -> (String, Vec<u32>, String) {
        let version = parse(name);
        (version.base, version.number, version.extension)
    }

    #[test]
    fn office_suffixes_are_versions() {
        assert_eq!(v("Отчёт_v_1_6.docx"), ("Отчёт".into(), vec![1, 6], "docx".into()));
        assert_eq!(v("Отчёт_v1.6.docx"), ("Отчёт".into(), vec![1, 6], "docx".into()));
        assert_eq!(v("Отчёт_v1_6.docx"), ("Отчёт".into(), vec![1, 6], "docx".into()));
        assert_eq!(v("Смета v2.xlsx"), ("Смета".into(), vec![2], "xlsx".into()));
        assert_eq!(v("План-ver_3_0_1.pdf"), ("План".into(), vec![3, 0, 1], "pdf".into()));
        assert_eq!(v("Модель_V_10.dwg"), ("Модель".into(), vec![10], "dwg".into()));
        assert_eq!(v("Записка_в_1_2.docx"), ("Записка".into(), vec![1, 2], "docx".into()));
        assert_eq!(v("Записка_v1.6"), ("Записка".into(), vec![1, 6], "".into()));
        assert_eq!(v("Схема_rev2.dwg"), ("Схема".into(), vec![2], "dwg".into()));
        assert_eq!(parse("Отчёт_v_1_6.docx").label(), "1.6");
    }

    #[test]
    fn ordinary_names_are_not_versions() {
        for name in ["Отчёт.docx", "Server2.txt", "Planv2.docx", "фото_2024_10_11.jpg",
                     "v1.6.docx", "Отчёт_v.docx", "Отчёт_v_1_6_final.docx", "Отчёт_v_1_2_3_4_5.docx"] {
            assert!(!is_versioned(name), "{name}");
        }
        assert_eq!(v("Отчёт.docx"), ("Отчёт".into(), vec![], "docx".into()));
    }

    #[test]
    fn own_templates_add_suffixes() {
        let (rules, errors) = Rules::new(true, &split_templates("_изм{N}; ({N}); _rev{A}; _{дата}; _{X}; _изм"));
        assert_eq!(errors, ["_{X}", "_изм"]);
        let v = |name: &str| { let version = parse_with(&rules, name); (version.base, version.number, version.extension) };
        let label = |name: &str| parse_with(&rules, name).label();
        assert_eq!(v("Отчёт_изм2.docx"), ("Отчёт".into(), vec![2], "docx".into()));
        assert_eq!(v("Отчёт изм.3.docx"), ("Отчёт".into(), vec![3], "docx".into()));
        assert_eq!(v("Отчёт-ИЗМ12.docx"), ("Отчёт".into(), vec![12], "docx".into()));
        assert_eq!(v("Отчёт (2).docx"), ("Отчёт".into(), vec![2], "docx".into()));
        assert_eq!(v("Схема_rev.B.dwg"), ("Схема".into(), vec![2], "dwg".into()));
        assert_eq!(label("Схема_revБ.dwg"), "Б");
        assert_eq!(v("План_2026-10-28.pdf"), ("План".into(), vec![2026, 10, 28], "pdf".into()));
        assert_eq!(label("План_28.10.2026.pdf"), "28.10.2026");
        assert!(parse_with(&rules, "План_2026-10-28.pdf").number > parse_with(&rules, "План_27.10.2026.pdf").number);
        // The built-in suffixes still work alongside, and can be switched off.
        assert_eq!(v("Отчёт_v_1_6.docx"), ("Отчёт".into(), vec![1, 6], "docx".into()));
        let (plain, _) = Rules::new(false, &[]);
        assert!(parse_with(&plain, "Отчёт_v_1_6.docx").number.is_empty());
        assert!(!is_versioned("Отчёт_изм2.docx"));
    }

    #[test]
    fn version_order_is_numeric() {
        assert!(parse("a_v_1_10.docx").number > parse("a_v_1_9.docx").number);
        assert!(parse("a_v_2.docx").number > parse("a_v_1_9.docx").number);
        assert!(parse("a_v_1.docx").number > parse("a.docx").number);
    }

    #[test]
    fn listed_versions_follow_sibling_creation_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("План.docx");
        let newer = dir.path().join("План_v_2.docx");
        let list = || crate::browser::scan_directory(dir.path(),100).unwrap();
        fs::write(&original,b"a").unwrap();
        let old = list();
        fs::write(&newer,b"b").unwrap();
        assert!(listed_family(&original,&old).is_empty());
        let members = listed_family(&original,&list());
        assert_eq!(members.len(),2);
        assert_eq!(members[0].path,newer);
        fs::remove_file(&newer).unwrap();
        assert!(listed_family(&original,&list()).is_empty());
    }

    #[test]
    fn family_lists_versions_of_one_document_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Отчёт.docx", "Отчёт_v_1_6.docx", "отчёт_V_1_10.docx", "Отчёт_v_1_9.docx",
                     "Отчёт_v_1_6.pdf", "Смета_v_1_6.docx"] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        fs::create_dir(dir.path().join("Отчёт_v_2.docx")).unwrap();
        let family = family(&dir.path().join("Отчёт_v_1_9.docx")).unwrap();
        let labels: Vec<_> = family.iter().map(|m| m.version.label()).collect();
        assert_eq!(labels, ["1.10", "1.9", "1.6", ""]);
        let previous = previous(&dir.path().join("Отчёт_v_1_9.docx")).unwrap().unwrap();
        assert_eq!(previous.version.label(), "1.6");
        assert!(super::previous(&dir.path().join("Отчёт.docx")).unwrap().is_none());
        assert!(super::family(&dir.path().join("Смета_v_1_6.docx")).unwrap().is_empty());
        assert!(same_document(&dir.path().join("Отчёт.docx"), &dir.path().join("Отчёт_v_3.docx")));
        assert!(!same_document(&dir.path().join("Отчёт.docx"), &dir.path().join("Отчёт_v_3.pdf")));
    }
}
