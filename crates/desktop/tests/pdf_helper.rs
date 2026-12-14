//! Exercise the real Papka executable, including the Windows job and output pipe.
use filemanager_core::preview_host::pdf_text;
use std::{fmt::Write, path::Path};

#[test]
fn isolated_pdf_page_does_not_return_text_from_another_page() {
    let exe = Path::new(env!("CARGO_BIN_EXE_filemanager-desktop"));
    let root = std::env::temp_dir().join(format!("papka-pdf-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("Документ.pdf");
    let stream = "BT /F1 12 Tf 20 90 Td (Test page) Tj ET";
    let mut pdf = "%PDF-1.4\n".to_owned();
    let mut refs = String::new();
    let body = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    for (i, obj) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 100] >>",
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
        "<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 7 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &body,
        "<< /Length 0 >>\nstream\n\nendstream",
    ]
    .iter()
    .enumerate()
    {
        writeln!(refs, "{:010} 00000 n ", pdf.len()).unwrap();
        writeln!(pdf, "{} 0 obj\n{obj}\nendobj", i + 1).unwrap();
    }
    let offset = pdf.len();
    writeln!(pdf,"xref\n0 8\n0000000000 65535 f \n{refs}trailer\n<< /Size 8 /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF").unwrap();
    std::fs::write(&path, pdf).unwrap();
    let first = pdf_text(exe, &path, 0);
    let blank = pdf_text(exe, &path, 1);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(root).unwrap();
    assert_eq!(first.unwrap().text, "Test page");
    assert!(blank.is_none());
}
