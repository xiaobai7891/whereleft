//! Has the program itself read PDF files.

use std::fs;
use std::path::Path;

use whereleft::content::pdf::Reader;

/// A file with one line on each page.
fn pdf(lines: &[&str]) -> Vec<u8> {
    let count = lines.len();
    let pages: Vec<String> = (0..count).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!("<</Type/Pages/Count {count}/Kids[{}]>>", pages.join(" ")),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    ];
    for (i, line) in lines.iter().enumerate() {
        let content = format!("BT /F1 24 Tf 72 700 Td ({line}) Tj ET");
        objects.push(format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents {} 0 R/Resources<</Font<</F1 3 0 R>>>>>>",
            5 + 2 * i
        ));
        objects.push(format!("<</Length {}>>stream\n{content}\nendstream", content.len()));
    }
    let (mut file, mut places) = ("%PDF-1.4\n".to_string(), vec![]);
    for (i, object) in objects.iter().enumerate() {
        places.push(file.len());
        file += &format!("{} 0 obj{object}endobj\n", i + 1);
    }
    let start = file.len();
    file += &format!("xref\n0 {}\n0000000000 65535 f \n", places.len() + 1);
    places.iter().for_each(|place| file += &format!("{place:010} 00000 n \n"));
    file += &format!("trailer<</Size {}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF", places.len() + 1);
    file.into_bytes()
}

#[test]
fn every_page_is_read_and_what_is_no_pdf_does_no_harm() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    };
    let good = write("合同 a.pdf", &pdf(&["first needle", "second page"]));
    let bad = write("bad.pdf", b"%PDF-1.4 this is nothing");
    // longer than Windows likes
    let deep = (0..4).fold(dir.path().to_path_buf(), |path, _| path.join("d".repeat(80)));
    fs::create_dir_all(&deep).unwrap();
    let deep = deep.join("a.pdf");
    fs::write(&deep, pdf(&["deep needle"])).unwrap();
    let mut reader = Reader::new(env!("CARGO_BIN_EXE_whereleft").into(), Default::default());
    assert!(reader.read(&deep).unwrap().contains("deep needle"));
    assert_eq!(reader.read(Path::new("a.pdf\nb.pdf")), None);
    for _ in 0..3 {
        let text = reader.read(&good).unwrap();
        assert!(text.contains("first needle") && text.contains("second page"), "{text:?}");
        assert!(reader.read(&bad).unwrap_or_default().trim().is_empty());
        assert_eq!(reader.read(&dir.path().join("missing.pdf")), None);
    }
    // a program that ends at once
    let mut other = Reader::new(Path::new(r"C:\Windows\System32\where.exe").into(), Default::default());
    assert_eq!(other.read(&good), None);
    assert_eq!(other.read(&good), None);
}
