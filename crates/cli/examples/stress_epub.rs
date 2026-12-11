//! Rewrites the title of every EPUB under a folder (use a throwaway copy!) and checks
//! the archive afterwards: title reads back, entries and order unchanged, every other
//! entry's CRC unchanged, mimetype first.
use book_manager_core::metadata::{self, Extracted, epub};
use std::fs::File;

fn entries(path: &std::path::Path) -> Vec<(String, u32)> {
    let mut archive = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
    (0..archive.len())
        .map(|i| {
            let e = archive.by_index_raw(i).unwrap();
            (e.name().unwrap().to_string(), e.crc32())
        })
        .collect()
}

fn main() {
    let root = std::env::args().nth(1).expect("folder");
    let (mut ok, mut skipped, mut bad) = (0, 0, 0);
    for entry in walkdir::WalkDir::new(&root).into_iter().flatten() {
        let path = entry.path();
        if path.to_string_lossy().contains("/.book-manager/")
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
        {
            continue;
        }
        let Ok(before) = epub::extract(path) else {
            skipped += 1;
            continue;
        };
        let opf_name = {
            let mut a = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
            epub::package(&mut a).unwrap().1
        };
        let old = entries(path);
        let wanted = format!("{} — edited & <checked>", before.title);
        match metadata::consolidate(
            path,
            "epub",
            &Extracted {
                title: wanted.clone(),
                ..Default::default()
            },
        ) {
            Ok(true) => {}
            other => {
                bad += 1;
                println!("NOT WRITTEN {}: {other:?}", path.display());
                continue;
            }
        }
        let new = entries(path);
        let after = epub::extract(path).unwrap();
        let same_layout = old.len() == new.len()
            && old
                .iter()
                .zip(&new)
                .all(|(a, b)| a.0 == b.0 && (a.0 == opf_name || a.1 == b.1));
        let mimetype_first = new.first().map(|e| e.0.as_str()) == old.first().map(|e| e.0.as_str());
        let unchanged_rest = after.author == before.author
            && after.isbn == before.isbn
            && after.publisher == before.publisher;
        if after.title == wanted && same_layout && mimetype_first && unchanged_rest {
            ok += 1
        } else {
            bad += 1;
            println!(
                "BAD {}: title_ok={} layout={} mimetype={} rest={}",
                path.display(),
                after.title == wanted,
                same_layout,
                mimetype_first,
                unchanged_rest
            );
        }
    }
    println!("ok {ok}, bad {bad}, unreadable (skipped) {skipped}");
}
