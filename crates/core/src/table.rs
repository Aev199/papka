//! Tables for the quick look: the start of a CSV file or of an Excel or
//! OpenDocument sheet, as text cells. Read-only, bounded in rows and columns.

use std::io::{self, Read};
use std::path::Path;

pub struct Table {
    /// Sheet names (one empty name for a CSV file).
    pub sheets: Vec<String>,
    pub sheet: usize,
    pub rows: Vec<Vec<String>>,
    /// More rows or columns than shown, or the preview reached its byte limit.
    pub cut: bool,
}

fn extension(path: &Path) -> String {
    path.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Whether the quick look shows `path` as a table.
pub fn is_table(path: &Path) -> bool {
    matches!(extension(path).as_str(), "csv" | "tsv" | "xlsx" | "xlsm" | "xlsb" | "xls" | "ods")
}

/// Reads at most `max_rows` × `max_columns` cells of sheet `sheet`.
pub fn read(path: &Path, sheet: usize, max_rows: usize, max_columns: usize) -> io::Result<Table> {
    crate::guard::catch("чтение таблицы", || read_unguarded(path, sheet, max_rows, max_columns))?
}

fn read_unguarded(path: &Path, sheet: usize, max_rows: usize, max_columns: usize) -> io::Result<Table> {
    match extension(path).as_str() {
        "csv" | "tsv" => read_csv(path, max_rows, max_columns),
        _ => read_sheet(path, sheet, max_rows, max_columns),
    }
}

fn read_csv(path: &Path, max_rows: usize, max_columns: usize) -> io::Result<Table> {
    const LIMIT: usize = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    let mut file = std::fs::File::open(path)?;
    file.by_ref().take(LIMIT as u64).read_to_end(&mut bytes)?;
    // A full buffer isn't necessarily a partial file. Probe a single byte
    // on the same stream without decoding it or trusting stale metadata.
    let partial = bytes.len() == LIMIT && file.read(&mut [0u8])? != 0;
    let text = decode(&bytes,partial);
    let delimiter = if extension(path) == "tsv" { '\t' } else { guess_delimiter(&text) };
    let (rows, cut) = parse_csv(&text, delimiter, max_rows, max_columns, partial);
    if partial && max_rows > 0 && max_columns > 0 && rows.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "первая строка не помещается в предпросмотр"));
    }
    Ok(Table { sheets: vec![String::new()], sheet: 0, rows, cut })
}

/// UTF-8 (with or without a BOM), else Windows-1251, as Russian Excel saves.
fn decode(bytes: &[u8], partial: bool) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // A cut in the middle of a character at the 4 MB limit.
        Err(error) if partial && error.error_len().is_none() => String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned(),
        Err(_) => encoding_rs::WINDOWS_1251.decode(bytes).0.into_owned(),
    }
}

/// The separator most used in the first line: `;` (Russian Excel), `,` or tab.
fn guess_delimiter(text: &str) -> char {
    let first = text.lines().next().unwrap_or("");
    let mut quoted = false;
    let mut counts = [0usize; 3];
    for c in first.chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => counts[0] += 1,
            ',' if !quoted => counts[1] += 1,
            '\t' if !quoted => counts[2] += 1,
            _ => {}
        }
    }
    let best = (0..3).max_by_key(|&index| (counts[index], 3 - index)).unwrap_or(0);
    [';', ',', '\t'][best]
}

/// Fields with quotes, doubled quotes and line breaks inside quotes.
fn parse_csv(text: &str, delimiter: char, max_rows: usize, max_columns: usize, partial: bool) -> (Vec<Vec<String>>, bool) {
    if max_rows == 0 || max_columns == 0 { return (Vec::new(), partial || !text.is_empty()); }
    let mut cut = partial;
    // Keep scanning quotes in omitted columns (they can include line
    // breaks), but never allocate a slot per hidden cell. Vec::truncate
    // after parsing retained all of that storage for the entire preview.
    let mut finish_cell = |row: &mut Vec<String>, field: &mut String| {
        if row.len() < max_columns {
            row.push(std::mem::take(field));
        } else {
            field.clear();
            cut = true;
        }
    };
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => { field.push('"'); chars.next(); }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            '\r' => {}
            '\n' => {
                finish_cell(&mut row, &mut field);
                rows.push(std::mem::take(&mut row));
                if rows.len() == max_rows { return (rows, cut || chars.peek().is_some()); }
            }
            c if c == delimiter => finish_cell(&mut row, &mut field),
            _ => field.push(c),
        }
    }
    // Only EOF can complete a final record without an unquoted newline.
    // Never show the prefix of a number or a quoted field as a real value.
    if partial { return (rows,true); }
    if !field.is_empty() || !row.is_empty() {
        finish_cell(&mut row, &mut field);
        rows.push(row);
    }
    (rows, cut)
}

fn read_sheet(path: &Path, sheet: usize, max_rows: usize, max_columns: usize) -> io::Result<Table> {
    use calamine::Reader;
    let mut workbook = calamine::open_workbook_auto(path).map_err(|error| io::Error::other(format!("таблица не прочитана: {error}")))?;
    let sheets = workbook.sheet_names();
    if sheets.is_empty() {
        return Err(io::Error::other("в книге нет листов"));
    }
    let sheet = sheet.min(sheets.len() - 1);
    let range = workbook.worksheet_range(&sheets[sheet]).map_err(|error| io::Error::other(format!("лист не прочитан: {error}")))?;
    let (height, width) = range.get_size();
    let rows = range.rows().take(max_rows)
        .map(|row| row.iter().take(max_columns).map(cell_text).collect())
        .collect();
    Ok(Table { sheets, sheet, rows, cut: height > max_rows || width > max_columns })
}

fn cell_text(cell: &calamine::Data) -> String {
    match cell {
        calamine::Data::Float(value) => number(*value),
        calamine::Data::DateTime(value) => match value.as_datetime() {
            Some(time) if time.time() == chrono::NaiveTime::MIN => time.format("%d.%m.%Y").to_string(),
            Some(time) => time.format("%d.%m.%Y %H:%M").to_string(),
            None => value.to_string(),
        },
        calamine::Data::Bool(value) => if *value { "ИСТИНА" } else { "ЛОЖЬ" }.into(),
        other => other.to_string(),
    }
}

/// 0.30000000000000004 reads as 0,3: ten significant digits, decimal comma.
fn number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{value:.0}");
    }
    // Fixed decimal places used to turn small coefficients into 0 or -0.
    // Keep ordinary decimals through 10^-9, then use a compact exponent
    // with the same ten-significant-digit limit and a decimal comma.
    if value.abs() < 1e-9 {
        let scientific = format!("{value:.9e}");
        if let Some((mantissa,power)) = scientific.split_once('e') {
            let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
            return format!("{}e{power}",mantissa.replace('.',","));
        }
    }
    let digits = (9 - value.abs().log10().floor() as i32).clamp(0,18) as usize;
    let text = format!("{value:.digits$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    text.replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_csv_with_semicolons_and_quotes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Ведомость.csv");
        let (text, _, _) = encoding_rs::WINDOWS_1251.encode("Марка;Кол-во;Примечание\r\nБ25;12;\"с \"\"добавкой\"\";\nвторая строка\"\r\nА500;3,5;\r\n");
        std::fs::write(&path, &text).unwrap();
        let table = read(&path, 0, 100, 10).unwrap();
        assert_eq!(table.rows[0], ["Марка", "Кол-во", "Примечание"]);
        assert_eq!(table.rows[1][2], "с \"добавкой\";\nвторая строка");
        assert_eq!(table.rows[2], ["А500", "3,5", ""]);
        assert!(!table.cut);
        let first = read(&path, 0, 1, 10).unwrap();
        assert_eq!(first.rows.len(), 1);
        assert!(first.cut);
    }

    #[test]
    fn a_truncated_csv_prefix_never_invents_a_complete_quantity() {
        const LIMIT: usize = 4*1024*1024;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Сводная.csv");
        let head = "Марка;Описание;Количество\n";
        // The visible prefix ends in the digit 1 of 12000, not a full value.
        let mut bytes = format!("{head}П1;\"фундамент\n").into_bytes();
        bytes.resize(LIMIT-3,b'x');
        bytes.extend_from_slice(b"\";12000\n");
        std::fs::write(&path,&bytes).unwrap();
        let preview = read(&path,0,200,30).unwrap();
        assert!(preview.cut,"4 MiB preview claimed to be the entire file");
        assert_eq!(preview.rows.len(),1);
        assert_eq!(preview.rows[0],["Марка","Описание","Количество"]);

        // No accidental case split at a quoted newline or half a Cyrillic letter.
        bytes.truncate(LIMIT-3);
        bytes.extend_from_slice("\nXЯя\"\n".as_bytes());
        std::fs::write(&path,&bytes).unwrap();
        let preview = read(&path,0,200,30).unwrap();
        assert!(preview.cut);
        assert_eq!(preview.rows.len(),1);
        assert_eq!(preview.rows[0][0],"Марка");

        // An exact-size file with no terminal newline has a genuine last record.
        let mut exact = head.as_bytes().to_vec();
        exact.resize(LIMIT-2,b'x');
        exact.extend_from_slice(b";7");
        std::fs::write(&path,&exact).unwrap();
        let full = read(&path,0,200,30).unwrap();
        assert!(!full.cut);
        assert_eq!(full.rows.len(),2);
        assert_eq!(full.rows[1][1],"7");

        // If there isn't even one complete record, don't call the file empty.
        let oversized = vec![b'X'; LIMIT+1];
        std::fs::write(&path,oversized).unwrap();
        assert!(read(&path,0,200,30).is_err());
    }

    #[test]
    fn a_final_windows_1251_letter_is_not_a_cut_utf8_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Таблица.tsv");
        let (bytes,_,_) = encoding_rs::WINDOWS_1251.encode("id\tcode\n1\tР");
        std::fs::write(&path,&bytes).unwrap();
        let table = read(&path,0,200,30).unwrap();
        assert_eq!(table.rows[1],["1","Р"]);
        assert!(!table.cut);
    }

    #[test]
    fn wide_csv_does_not_keep_an_allocation_for_every_hidden_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Матрица.csv");
        let mut input = String::from("Марка;Длина;Описание\nБ1;4,5;");
        input.push_str(&";".repeat(65_536));
        input.push_str("\"скрытая\nстрока\";\"\"\"А\"\"\"\nБ2;7,25;хвост");
        std::fs::write(&path,input).unwrap();
        let table = read(&path,0,200,2).unwrap();
        assert!(table.cut);
        assert_eq!(table.rows.len(),3);
        assert_eq!(table.rows[1],["Б1","4,5"]);
        assert_eq!(table.rows[2],["Б2","7,25"]);
        let retained = table.rows[1].capacity();
        println!("wide CSV: allocated {retained} cell slots for two visible columns");
        assert!(retained<=8,"kept storage for {retained} cells instead of 2");
        let single = read(&path,0,1,2).unwrap();
        assert!(single.cut);
        assert_eq!(single.rows.len(),1);

        std::fs::write(&path,"A;B;C\n1;2;3\n").unwrap();
        let limited = read(&path,0,2,2).unwrap();
        assert!(limited.cut,"lost the column limit at an exact row boundary");
        assert_eq!(limited.rows[1],["1","2"]);
        assert!(!read(&path,0,2,3).unwrap().cut);
        let empty = read(&path,0,0,3).unwrap();
        assert!(empty.cut && empty.rows.is_empty());
    }

    #[test]
    fn delimiters_and_numbers() {
        assert_eq!(guess_delimiter("a,b,\"c;d\"\n"), ',');
        assert_eq!(guess_delimiter("a\tb\tc"), '\t');
        assert_eq!(guess_delimiter("a;b"), ';');
        assert_eq!(number(0.1 + 0.2), "0,3");
        assert_eq!(number(12.0), "12");
        assert_eq!(number(-1234.5678), "-1234,5678");
        assert!(is_table(Path::new("Смета.XLSX")));
        assert!(!is_table(Path::new("Записка.docx")));
    }

    #[test]
    fn a_nonzero_workbook_value_does_not_appear_to_be_zero() {
        for (input,expected) in [(4.75e-13,"4,75e-13"),(-3.125e-14,"-3,125e-14"),
            (1.23456789123e-9,"0,000000001234567891"),(1.0e-8,"0,00000001"),(0.0,"0")] {
            assert_eq!(cell_text(&calamine::Data::Float(input)),expected);
        }
        for input in [f64::MIN_POSITIVE,-f64::MIN_POSITIVE,f64::from_bits(1),-f64::from_bits(1)] {
            let shown: f64 = number(input).replace(',',".").parse().unwrap();
            assert_ne!(shown,0.);
            assert_eq!(shown.is_sign_negative(),input.is_sign_negative());
        }
    }

    #[test]
    fn a_damaged_workbook_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Смета.xlsx");
        std::fs::write(&path, b"not a workbook").unwrap();
        assert!(read(&path, 0, 10, 10).is_err());
    }
}
