//! Fixtures shared by the integration tests: a temporary bookshelf, and minimal but
//! valid EPUB and PDF files built byte by byte.
#![allow(dead_code)]

use book_manager_core::Library;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub struct Shelf {
    pub dir: TempDir,
    pub library: Library,
}

impl Shelf {
    pub fn new() -> Shelf {
        let dir = TempDir::new().unwrap();
        let library = Library::open(dir.path(), None).unwrap();
        Shelf { dir, library }
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.library.root().join(relative)
    }

    pub fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    pub fn sql<T: rusqlite::types::FromSql>(&self, query: &str) -> T {
        let connection = rusqlite::Connection::open(self.library.db_path()).unwrap();
        connection.query_row(query, [], |row| row.get(0)).unwrap()
    }

    pub fn exec(&self, statement: &str) {
        let connection = rusqlite::Connection::open(self.library.db_path()).unwrap();
        connection.execute_batch(statement).unwrap();
    }
}

pub const CONTAINER: &str = r#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="content.opf"/></rootfiles></container>"#;

/// An EPUB with `mimetype` stored first, as real EPUBs have it.
pub fn epub_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buffer);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        for (name, content) in entries {
            zip.start_file(*name, deflated).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap();
    }
    buffer.into_inner()
}

pub fn simple_epub(opf: &str) -> Vec<u8> {
    epub_bytes(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("content.opf", opf.as_bytes()),
    ])
}

/// A classic-xref PDF built from object bodies (object N is `objects[N-1]`).
/// A body may contain `STREAM:<bytes>`, which becomes a stream with the right length.
pub fn pdf_bytes(objects: &[Vec<u8>], root: usize, info: Option<usize>) -> Vec<u8> {
    let mut buffer = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0usize; objects.len() + 1];
    for (index, body) in objects.iter().enumerate() {
        offsets[index + 1] = buffer.len();
        buffer.extend(format!("{} 0 obj\n", index + 1).as_bytes());
        buffer.extend(body);
        buffer.extend(b"\nendobj\n");
    }
    let xref = buffer.len();
    buffer.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in &offsets[1..] {
        buffer.extend(format!("{offset:010} 00000 n \n").as_bytes());
    }
    let info = info.map(|n| format!(" /Info {n} 0 R")).unwrap_or_default();
    buffer.extend(
        format!(
            "trailer\n<< /Size {} /Root {root} 0 R{info} >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    buffer
}

pub fn simple_pdf(info: &str) -> Vec<u8> {
    pdf_bytes(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".to_vec(),
            info.as_bytes().to_vec(),
        ],
        1,
        Some(4),
    )
}

pub fn stream(dictionary: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dictionary} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend(data);
    body.extend(b"\nendstream");
    body
}

pub fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}
