//! Filename and folder heuristics shared by sync, metadata refresh and organization.

use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

/// Go's `filepath.Ext`: the suffix from the final dot of the last path element.
pub fn go_ext(name: &str) -> &str {
    let tail_start = name.rfind('/').map_or(0, |index| index + 1);
    match name[tail_start..].rfind('.') {
        Some(dot) => &name[tail_start + dot..],
        None => "",
    }
}

pub fn stem(name: &str) -> &str {
    &name[..name.len() - go_ext(name).len()]
}

/// Title and author guessed from an `Author - Title.ext` filename.
pub fn display_metadata(filename: &str) -> (String, String) {
    let base = stem(filename);
    match base.split_once(" - ") {
        Some((author, title)) => (title.trim().to_string(), author.trim().to_string()),
        None => (base.to_string(), String::new()),
    }
}

/// Older builds stored PDF escape sequences as literal text; such rows are re-read once.
pub fn metadata_cache_usable(title: &str, author: &str) -> bool {
    !title.contains('\\') && !author.contains('\\')
}

/// Rejects placeholder titles such as `0 (2)` that comic archives often carry.
pub fn meaningful_title(title: &str) -> bool {
    title
        .trim()
        .chars()
        .filter(|c| c.is_alphabetic() || c.is_numeric())
        .count()
        >= 4
}

pub fn normalize_isbn(value: &str) -> String {
    let isbn: String = value
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == 'X')
        .collect();
    if isbn.len() == 10 || isbn.len() == 13 {
        isbn
    } else {
        String::new()
    }
}

static VOLUME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(.*?)(?:,?[\t\n\x0C\r ]*vol(?:ume)?\.?[\t\n\x0C\r ]*|[\t\n\x0C\r ]+v)([0-9]+)$",
    )
    .unwrap()
});

/// Series and index from `Name Vol. 3`-style filenames, or from a parent folder
/// whose name matches the filename. Many converted EPUBs carry no series metadata,
/// so this is the common path, not a rare fallback.
pub fn series_from_filename(path: &Path) -> (String, String) {
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let base = stem(filename);
    let parent = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let (mut name, mut index) = (String::new(), String::new());
    if let Some(captures) = VOLUME.captures(base) {
        name = captures[1].trim().to_string();
        index = captures[2].to_string();
    }
    let mut candidate = if name.is_empty() { base } else { name.as_str() };
    if let Some((_, after)) = candidate.split_once(" - ")
        && !after.trim().is_empty()
    {
        candidate = after;
    }
    if parent.len() > 3 && folder_matches_filename(parent, candidate) {
        return (parent.to_string(), index);
    }
    if !index.is_empty() {
        return (name, index);
    }
    (String::new(), String::new())
}

/// Tolerates singular/plural and punctuation differences between folder and file.
fn folder_matches_filename(folder: &str, filename: &str) -> bool {
    let (left, right) = (normalize_name(folder), normalize_name(filename));
    if left.is_empty() || right.is_empty() {
        return false;
    }
    right.starts_with(&left)
        || left.starts_with(&right)
        || format!("{right}s").starts_with(&left)
        || format!("{left}s").starts_with(&right)
}

fn normalize_name(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphabetic() || c.is_numeric())
        .collect()
}

/// A path component safe on macOS, Windows and Linux.
pub fn sanitize_path_part(value: &str) -> String {
    let replaced: String = value
        .trim()
        .chars()
        .map(|c| {
            if (c as u32) < 32 || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = replaced.trim_matches(|c| c == ' ' || c == '.');
    if trimmed.is_empty() {
        return "Untitled".to_string();
    }
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(trimmed))
    {
        return format!("_{trimmed}");
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_and_display_metadata_follow_go() {
        assert_eq!(go_ext("a/b.c/Book.EPUB"), ".EPUB");
        assert_eq!(go_ext("noext"), "");
        assert_eq!(
            display_metadata("Robert Greene - The 48 Laws of Power.epub"),
            ("The 48 Laws of Power".into(), "Robert Greene".into())
        );
        assert_eq!(
            display_metadata("Plain.pdf"),
            ("Plain".into(), String::new())
        );
    }

    #[test]
    fn series_falls_back_to_filename_and_folder() {
        // Ported from TestSeriesFallsBackToFilenameAndFolder.
        let cases = [
            (
                "x/My Hero Academia Vigilantes/Kohei Horikoshi - My Hero Academia Vigilantes, Vol 7.epub",
                "My Hero Academia Vigilantes",
                "7",
            ),
            (
                "x/My Hero Academia Vigilantes/My Hero Academia Vigilantes Vol 1.epub",
                "My Hero Academia Vigilantes",
                "1",
            ),
            (
                "x/My Hero Academia Vigilantes/Kohei Horikoshi - My Hero Academia, Vigilante, Vol 6.cbz",
                "My Hero Academia Vigilantes",
                "6",
            ),
            ("tmp/Some Book, Volume 12.epub", "Some Book", "12"),
            (
                "My Hero Academia Vigilantes/My Hero Academia Vigilante Vol. 7.epub",
                "My Hero Academia Vigilantes",
                "7",
            ),
            ("Comics/Saga, Volume 3.cbz", "Saga", "3"),
            ("Comics/Saga v12.cbz", "Saga", "12"),
            ("Berserk/Kentaro Miura - Berserk.epub", "Berserk", ""),
            ("Novels/Standalone.epub", "", ""),
        ];
        for (path, series, index) in cases {
            assert_eq!(
                series_from_filename(Path::new(path)),
                (series.to_string(), index.to_string()),
                "{path}"
            );
        }
    }

    #[test]
    fn placeholder_titles_are_not_meaningful() {
        assert!(!meaningful_title("0 (2)"));
        assert!(meaningful_title("Dune"));
    }

    #[test]
    fn isbn_and_path_parts() {
        assert_eq!(
            normalize_isbn("urn:isbn:978-0-13-468599-1"),
            "9780134685991"
        );
        assert_eq!(normalize_isbn("uuid:1234"), "");
        assert_eq!(sanitize_path_part(" a/b:c. "), "a_b_c");
        assert_eq!(sanitize_path_part("con"), "_con");
        assert_eq!(sanitize_path_part(" .. "), "Untitled");
    }
}
