//! Reading and rewriting book files. Ported from the legacy Go tests, plus checks that
//! rewrites are safe: other entries untouched, unique ids kept, permissions kept, PDF
//! original bytes preserved.

mod common;
use book_manager_core::metadata::{self, Extracted, epub, pdf};
use common::*;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;

fn temp_file(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    (dir, path)
}

#[test]
fn epub2_cover_from_meta() {
    let bytes = epub_bytes(&[
        ("META-INF/container.xml", br#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#),
        ("OEBPS/content.opf", br#"<package><metadata><meta name="cover" content="cover-image"/></metadata><manifest><item id="cover-image" href="images/cover%20art.jpg" media-type="image/jpeg"/></manifest></package>"#),
        ("OEBPS/images/cover art.jpg", b"cover bytes"),
    ]);
    let (_dir, path) = temp_file("cover.epub", &bytes);
    assert_eq!(
        epub::cover(&path).unwrap(),
        (b"cover bytes".to_vec(), "image/jpeg".to_string())
    );
}

#[test]
fn epub_identifier_and_publication_data_round_trip() {
    let opf = r#"<package xmlns:opf="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>A Book</dc:title><dc:creator>Jane Doe</dc:creator><dc:publisher>Example Press</dc:publisher><dc:date>2024-01-02</dc:date><dc:language>en</dc:language><dc:identifier id="uid">urn:uuid:1b2c3d4e-0000-4000-8000-000000000001</dc:identifier><dc:identifier opf:scheme="ISBN">9780306406157</dc:identifier></metadata></package>"#;
    let (_dir, path) = temp_file("metadata.epub", &simple_epub(opf));
    let found = epub::extract(&path).unwrap();
    assert_eq!(
        (
            found.title.as_str(),
            found.author.as_str(),
            found.publisher.as_str(),
            found.published_at.as_str(),
            found.isbn.as_str()
        ),
        (
            "A Book",
            "Jane Doe",
            "Example Press",
            "2024-01-02",
            "9780306406157"
        )
    );
    let desired = Extracted {
        title: "Updated & <Book>".into(),
        author: "New Author".into(),
        publisher: "New Press".into(),
        published_at: "2025".into(),
        isbn: "9783161484100".into(),
        language: "es".into(),
        series: "Saga".into(),
        series_index: "2".into(),
        ..Default::default()
    };
    assert!(metadata::consolidate(&path, "epub", &desired).unwrap());
    let updated = epub::extract(&path).unwrap();
    assert_eq!(updated.title, "Updated & <Book>");
    assert_eq!(
        (
            updated.author.as_str(),
            updated.publisher.as_str(),
            updated.language.as_str()
        ),
        ("New Author", "New Press", "es")
    );
    assert_eq!(
        (
            updated.isbn.as_str(),
            updated.series.as_str(),
            updated.series_index.as_str()
        ),
        ("9783161484100", "Saga", "2")
    );
    let opf = read_entry(&path, "content.opf");
    assert!(
        opf.contains("urn:uuid:1b2c3d4e-0000-4000-8000-000000000001"),
        "unique identifier must survive: {opf}"
    );
    // Nothing left to change: a second consolidation is a no-op.
    assert!(!metadata::consolidate(&path, "epub", &desired).unwrap());
}

fn read_entry(path: &std::path::Path, name: &str) -> String {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut text = String::new();
    archive
        .by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

#[test]
fn epub_rewrite_keeps_other_entries_order_and_permissions() {
    let bytes = epub_bytes(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        (
            "content.opf",
            b"<package><metadata><title>Old</title></metadata></package>",
        ),
        ("chapter.xhtml", b"<html>$1 and ${name} stay literal</html>"),
    ]);
    let (_dir, path) = temp_file("book.epub", &bytes);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    metadata::consolidate(
        &path,
        "epub",
        &Extracted {
            title: "Price: $5 ${x}".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "mimetype",
            "META-INF/container.xml",
            "content.opf",
            "chapter.xhtml"
        ]
    );
    assert_eq!(
        archive.by_name("mimetype").unwrap().compression(),
        zip::CompressionMethod::Stored
    );
    drop(archive);
    assert_eq!(
        read_entry(&path, "chapter.xhtml"),
        "<html>$1 and ${name} stay literal</html>"
    );
    assert_eq!(
        epub::extract(&path).unwrap().title,
        "Price: $5 ${x}",
        "replacement text with $ must not be expanded"
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );
    let leftovers = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
    assert_eq!(leftovers, 1, "no temp files left behind");
}

#[test]
fn epub_series_from_calibre_and_epub3_collections() {
    let (_a, calibre) = temp_file(
        "a.epub",
        &simple_epub(
            r#"<package><metadata><title>MHA Vigilantes, Vol 3</title><meta name="calibre:series" content="My Hero Academia: Vigilantes"/><meta name="calibre:series_index" content="3"/></metadata></package>"#,
        ),
    );
    let found = epub::extract(&calibre).unwrap();
    assert_eq!(
        (found.series.as_str(), found.series_index.as_str()),
        ("My Hero Academia: Vigilantes", "3")
    );
    let (_b, epub3) = temp_file(
        "b.epub",
        &simple_epub(
            r##"<package><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><meta property="belongs-to-collection" id="c01">My Hero Academia: Vigilantes</meta><meta property="collection-type" refines="#c01">series</meta><meta property="group-position" refines="#c01">3</meta></metadata></package>"##,
        ),
    );
    let found = epub::extract(&epub3).unwrap();
    assert_eq!(
        (found.series.as_str(), found.series_index.as_str()),
        ("My Hero Academia: Vigilantes", "3")
    );
}

#[test]
fn epub_parsing_matches_go_semantics() {
    // Last repeated element wins; text in nested elements is ignored; entities resolve.
    let package = epub::parse_opf(r#"<package><metadata><dc:title>First</dc:title><dc:creator>A</dc:creator><dc:creator>B</dc:creator><dc:title>Has <i>nested</i> text &amp; more &#233;</dc:title></metadata></package>"#).unwrap();
    assert_eq!(package.title, "Has  text & more é");
    assert_eq!(package.creator, "B");
}

#[test]
fn pdf_info_dictionary_utf16_and_bookmarks() {
    let (_a, plain) = temp_file(
        "a.pdf",
        &simple_pdf("<< /Title (A PDF Title) /Author (Jane Doe) >>"),
    );
    assert_eq!(
        pdf::title_author(&plain),
        ("A PDF Title".into(), "Jane Doe".into())
    );

    let expected = "What you need to know about dates and times in computing";
    let mut hex = String::from("FEFF");
    for unit in expected.encode_utf16() {
        hex.push_str(&format!("{unit:04X}"));
    }
    let (_b, utf16) = temp_file("b.pdf", &simple_pdf(&format!("<< /Title <{hex}> >>")));
    assert_eq!(pdf::title_author(&utf16).0, expected);

    let with_outline = pdf_bytes(
        &[
            b"<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".to_vec(),
            b"<< /Title (Correct Title) /Author (Jane Doe) >>".to_vec(),
            b"<< /Type /Outlines /First 6 0 R /Last 6 0 R /Count 1 >>".to_vec(),
            b"<< /Title (Garbled Bookmark) /Parent 5 0 R >>".to_vec(),
        ],
        1,
        Some(4),
    );
    let (_c, outline) = temp_file("c.pdf", &with_outline);
    assert_eq!(
        pdf::title_author(&outline),
        ("Correct Title".into(), "Jane Doe".into())
    );

    // Values stored as indirect references (seen in the real library).
    let indirect = pdf_bytes(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".to_vec(),
            b"<< /Title 5 0 R /Author 6 0 R >>".to_vec(),
            b"(Indirect Title)".to_vec(),
            b"(Indirect Author)".to_vec(),
        ],
        1,
        Some(4),
    );
    let (_d, indirect) = temp_file("d.pdf", &indirect);
    assert_eq!(
        pdf::title_author(&indirect),
        ("Indirect Title".into(), "Indirect Author".into())
    );
}

#[test]
fn pdf_metadata_is_appended_and_original_bytes_preserved() {
    let original = simple_pdf("<< /Title (Old Title) /Producer (Kept Producer) >>");
    let (_dir, path) = temp_file("book.pdf", &original);
    let desired = Extracted {
        title: "Ñew Títle".into(),
        author: "Jane Doe".into(),
        ..Default::default()
    };
    assert!(metadata::consolidate(&path, "pdf", &desired).unwrap());
    let written = std::fs::read(&path).unwrap();
    assert!(
        written.starts_with(&original),
        "incremental update must keep the original bytes"
    );
    assert!(written.len() > original.len());
    assert_eq!(
        pdf::title_author(&path),
        ("Ñew Títle".into(), "Jane Doe".into())
    );
    let document = lopdf::Document::load(&path).unwrap();
    let info = document
        .get_dictionary(
            document
                .trailer
                .get(b"Info")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        info.get(b"Producer").unwrap().as_str().unwrap(),
        b"Kept Producer"
    );
    assert!(
        !metadata::consolidate(&path, "pdf", &desired).unwrap(),
        "no-op when already current"
    );
}

#[test]
fn pdf_without_info_gets_one() {
    let original = pdf_bytes(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".to_vec(),
        ],
        1,
        None,
    );
    let (_dir, path) = temp_file("book.pdf", &original);
    metadata::consolidate(
        &path,
        "pdf",
        &Extracted {
            title: "Fresh".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(pdf::title_author(&path).0, "Fresh");
}

#[test]
fn damaged_pdf_is_never_rewritten() {
    let mut damaged = simple_pdf("<< /Title (Old) >>");
    let at = damaged.windows(9).rposition(|w| w == b"startxref").unwrap();
    damaged.truncate(at);
    damaged.extend(b"startxref\n99999\n%%EOF\n");
    let (_dir, path) = temp_file("broken.pdf", &damaged);
    let result = metadata::consolidate(
        &path,
        "pdf",
        &Extracted {
            title: "New".into(),
            ..Default::default()
        },
    );
    assert!(result.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), damaged, "file untouched");
}

#[test]
fn pdf_cover_extracts_first_page_jpeg() {
    let jpeg = [
        0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0xFF,
        0xD9,
    ];
    let bytes = pdf_bytes(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject << /Im1 4 0 R >> >> >>".to_vec(),
            stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode", &jpeg),
        ],
        1,
        None,
    );
    let (_dir, path) = temp_file("cover.pdf", &bytes);
    assert_eq!(pdf::embedded_cover(&path).unwrap(), jpeg.to_vec());
}
