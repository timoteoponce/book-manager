//! EPUB reading (OPF metadata, cover) and rewriting.
//!
//! Parsing mirrors what the legacy Go `encoding/xml` structs produced, so titles in an
//! existing catalogue stay identical: elements match by local name whatever their
//! namespace prefix, only text directly inside an element counts, and when an element
//! repeats (two `dc:creator`s) the last one wins.

use super::Extracted;
use super::naming::{normalize_isbn, series_from_filename};
use crate::error::{Error, Result};
use crate::fsutil::atomic_rewrite;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use regex::Regex;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use zip::ZipArchive;
use zip::write::{SimpleFileOptions, ZipWriter};

#[derive(Debug, Default)]
pub struct OpfMeta {
    pub name: String,
    pub content: String,
    pub id: String,
    pub property: String,
    pub refines: String,
    pub value: String,
}

#[derive(Debug, Default)]
pub struct ManifestItem {
    pub id: String,
    pub href: String,
    pub media_type: String,
    pub properties: String,
}

#[derive(Debug, Default)]
pub struct Package {
    pub title: String,
    pub creator: String,
    pub publisher: String,
    pub date: String,
    pub language: String,
    pub description: String,
    /// `(value, scheme)` for every `dc:identifier`.
    pub identifiers: Vec<(String, String)>,
    pub metas: Vec<OpfMeta>,
    pub manifest: Vec<ManifestItem>,
}

fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

fn attribute(element: &BytesStart, wanted: &str) -> String {
    element
        .attributes()
        .flatten()
        .find(|attr| local(attr.key.as_ref()) == wanted)
        .and_then(|attr| {
            attr.normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned())
        })
        .unwrap_or_default()
}

fn read_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<String> {
    let mut entry = archive
        .by_name(name)
        .map_err(|e| Error::other(format!("{name}: {e}")))?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Direct-child text collector, the equivalent of a Go `xml:",chardata"` field.
struct Text {
    depth: usize,
    value: String,
}

/// Parse `META-INF/container.xml` and the OPF it points to. Returns the package and
/// the OPF path inside the archive.
pub fn package(archive: &mut ZipArchive<File>) -> Result<(Package, String)> {
    let container = read_entry(archive, "META-INF/container.xml")
        .map_err(|_| Error::other("epub package not found"))?;
    let mut rootfile = String::new();
    let mut reader = Reader::from_str(&container);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) if local(e.name().as_ref()) == "rootfile" => {
                rootfile = attribute(&e, "full-path");
                break;
            }
            Ok(Event::Eof) => break,
            Err(_) => return Err(Error::other("invalid epub container")),
            _ => {}
        }
    }
    if rootfile.is_empty() {
        return Err(Error::other("epub package not found"));
    }
    let opf = read_entry(archive, &rootfile).map_err(|_| Error::other("opf package not found"))?;
    Ok((parse_opf(&opf)?, rootfile))
}

pub fn parse_opf(opf: &str) -> Result<Package> {
    let mut package = Package::default();
    let mut reader = Reader::from_str(opf);
    // Element names from the root down to the current element.
    let mut stack: Vec<String> = Vec::new();
    let mut text: Option<Text> = None;
    let mut pending_meta: Option<OpfMeta> = None;
    let mut pending_identifier: Option<String> = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| Error::other(format!("opf: {e}")))?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(event, Event::Empty(_));
                let name = local(e.name().as_ref()).to_string();
                if stack.len() == 2 && stack[1] == "metadata" {
                    match name.as_str() {
                        "meta" => {
                            pending_meta = Some(OpfMeta {
                                name: attribute(e, "name"),
                                content: attribute(e, "content"),
                                id: attribute(e, "id"),
                                property: attribute(e, "property"),
                                refines: attribute(e, "refines"),
                                value: String::new(),
                            });
                        }
                        "identifier" => pending_identifier = Some(attribute(e, "scheme")),
                        _ => {}
                    }
                    text = Some(Text {
                        depth: stack.len() + 1,
                        value: String::new(),
                    });
                } else if stack.len() == 2 && stack[1] == "manifest" && name == "item" {
                    package.manifest.push(ManifestItem {
                        id: attribute(e, "id"),
                        href: attribute(e, "href"),
                        media_type: attribute(e, "media-type"),
                        properties: attribute(e, "properties"),
                    });
                }
                if empty {
                    close(
                        &mut package,
                        &name,
                        stack.len() + 1,
                        &mut text,
                        &mut pending_meta,
                        &mut pending_identifier,
                    );
                } else {
                    stack.push(name);
                }
            }
            Event::End(_) => {
                let depth = stack.len();
                if let Some(name) = stack.pop() {
                    close(
                        &mut package,
                        &name,
                        depth,
                        &mut text,
                        &mut pending_meta,
                        &mut pending_identifier,
                    );
                }
            }
            Event::Text(ref t) => push_text(&mut text, stack.len(), &t.xml10_content()),
            Event::CData(ref c) => push_text(&mut text, stack.len(), &c.clone().into_inner()),
            Event::GeneralRef(ref r) => {
                let resolved = match r.resolve_char_ref() {
                    Ok(Some(character)) => Some(character.to_string()),
                    _ => resolve_predefined_entity(&r.clone().into_inner()).map(str::to_string),
                };
                if let Some(value) = resolved {
                    push_text(&mut text, stack.len(), &value);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(package)
}

fn push_text(text: &mut Option<Text>, depth: usize, value: &str) {
    if let Some(text) = text
        && text.depth == depth
    {
        text.value.push_str(value);
    }
}

fn close(
    package: &mut Package,
    name: &str,
    depth: usize,
    text: &mut Option<Text>,
    meta: &mut Option<OpfMeta>,
    identifier: &mut Option<String>,
) {
    let Some(current) = text.as_ref().filter(|t| t.depth == depth) else {
        return;
    };
    let value = current.value.clone();
    *text = None;
    match name {
        "title" => package.title = value,
        "creator" => package.creator = value,
        "publisher" => package.publisher = value,
        "date" => package.date = value,
        "language" => package.language = value,
        "description" => package.description = value,
        "identifier" => package
            .identifiers
            .push((value, identifier.take().unwrap_or_default())),
        "meta" => {
            if let Some(mut item) = meta.take() {
                item.value = value;
                package.metas.push(item);
            }
        }
        _ => {}
    }
}

fn open(path: &Path) -> Result<ZipArchive<File>> {
    ZipArchive::new(File::open(path)?).map_err(|e| Error::other(format!("not a zip archive: {e}")))
}

/// Title and creator, trimmed: what sync stores for an EPUB.
pub fn title_author(path: &Path) -> (String, String) {
    match open(path).and_then(|mut archive| package(&mut archive)) {
        Ok((package, _)) => (
            package.title.trim().to_string(),
            package.creator.trim().to_string(),
        ),
        Err(_) => (String::new(), String::new()),
    }
}

/// Series from `calibre:series`, then EPUB 3 collections.
pub fn series(package: &Package) -> (String, String) {
    let (mut series, mut index) = (String::new(), String::new());
    let mut collections: Vec<(String, String)> = Vec::new();
    let mut series_collections: Vec<String> = Vec::new();
    for item in &package.metas {
        match item.name.to_lowercase().as_str() {
            "calibre:series" => series = item.content.trim().to_string(),
            "calibre:series_index" => index = item.content.trim().to_string(),
            _ => {}
        }
        match item.property.to_lowercase().as_str() {
            "belongs-to-collection" => {
                collections.push((item.id.clone(), item.value.trim().to_string()))
            }
            "collection-type" if item.value.trim().eq_ignore_ascii_case("series") => {
                series_collections.push(item.refines.trim_start_matches('#').to_string())
            }
            "group-position" if series.is_empty() => index = item.value.trim().to_string(),
            _ => {}
        }
    }
    if series.is_empty()
        && let Some((_, value)) = collections
            .iter()
            .find(|(id, _)| series_collections.is_empty() || series_collections.contains(id))
    {
        series = value.clone();
    }
    (series, index)
}

pub fn extract(path: &Path) -> Result<Extracted> {
    let (package, _) = package(&mut open(path)?)?;
    let (mut series_name, mut series_index) = series(&package);
    if series_name.is_empty() {
        (series_name, series_index) = series_from_filename(path);
    }
    let isbn = package
        .identifiers
        .iter()
        .map(|(value, _)| normalize_isbn(value))
        .find(|isbn| !isbn.is_empty())
        .unwrap_or_default();
    Ok(Extracted {
        title: package.title.trim().to_string(),
        author: package.creator.trim().to_string(),
        publisher: package.publisher.trim().to_string(),
        published_at: package.date.trim().to_string(),
        isbn,
        language: package.language.trim().to_string(),
        description: package.description.trim().to_string(),
        series: series_name,
        series_index,
    })
}

/// Cover image bytes and media type.
pub fn cover(path: &Path) -> Result<(Vec<u8>, String)> {
    let mut archive = open(path)?;
    let (package, opf_path) = package(&mut archive)?;
    let cover_id = package
        .metas
        .iter()
        .find(|item| item.name.eq_ignore_ascii_case("cover"))
        .map(|item| item.content.clone())
        .unwrap_or_default();
    let selected = package
        .manifest
        .iter()
        .find(|item| {
            (!cover_id.is_empty() && item.id == cover_id)
                || item
                    .properties
                    .split_whitespace()
                    .any(|w| w == "cover-image")
        })
        .or_else(|| {
            package.manifest.iter().find(|item| {
                item.media_type.starts_with("image/")
                    && format!("{} {}", item.id, item.href)
                        .to_lowercase()
                        .contains("cover")
            })
        })
        .ok_or_else(|| Error::NotFound("cover image not found".into()))?;
    let href = percent_decode(&selected.href);
    let base = opf_path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let wanted = clean_path(&if base.is_empty() {
        href
    } else {
        format!("{base}/{href}")
    });
    let names: Vec<String> = archive
        .file_names()
        .filter_map(|name| name.ok().map(|n| n.into_owned()))
        .collect();
    let name = names
        .into_iter()
        .find(|name| clean_path(name) == wanted)
        .ok_or_else(|| Error::NotFound("cover file not found".into()))?;
    let mut entry = archive
        .by_name(&name)
        .map_err(|e| Error::other(e.to_string()))?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes)?;
    Ok((bytes, selected.media_type.clone()))
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(
                std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("zz"),
                16,
            )
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `path.Clean` for slash-separated archive paths.
fn clean_path(value: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in value.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Whether writing `desired` would change what the file already says.
pub fn differs(current: &Extracted, desired: &Extracted) -> bool {
    let changed = |want: &str, have: &str| !want.is_empty() && want != have;
    changed(&desired.title, &current.title)
        || changed(&desired.author, &current.author)
        || changed(&desired.publisher, &current.publisher)
        || changed(&desired.published_at, &current.published_at)
        || changed(&desired.isbn, &current.isbn)
        || changed(&desired.language, &current.language)
        || changed(&desired.description, &current.description)
        || changed(&desired.series, &current.series)
        || changed(&desired.series_index, &current.series_index)
}

/// Go `xml.EscapeText`.
pub fn xml_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            other => out.push(other),
        }
    }
    out
}

fn element_pattern(tag: &str) -> Regex {
    Regex::new(&format!(
        r"(?s)(<(?:[A-Za-z0-9_-]+:)?{tag}\b[^>]*>)(.*?)(</(?:[A-Za-z0-9_-]+:)?{tag}\s*>)"
    ))
    .unwrap()
}

fn insert_before_metadata_end(text: &mut String, element: &str) {
    if let Some(index) = text.to_lowercase().find("</metadata>") {
        text.insert_str(index, element);
    }
}

/// The element name to use when adding a Dublin Core element.
fn dc_name(text: &str, tag: &str) -> String {
    if text.contains("xmlns:dc=") {
        format!("dc:{tag}")
    } else {
        tag.to_string()
    }
}

fn set_meta(text: &mut String, name: &str, value: &str) {
    let pattern = Regex::new(&format!(
        r#"<meta\b[^>]*\bname\s*=\s*["']{}["'][^>]*>"#,
        regex::escape(name)
    ))
    .unwrap();
    let content = Regex::new(r#"\bcontent\s*=\s*("[^"]*"|'[^']*')"#).unwrap();
    let escaped = xml_escape(value);
    if pattern.is_match(text) {
        *text = pattern
            .replace_all(text, |caps: &regex::Captures| {
                let tag = &caps[0];
                if content.is_match(tag) {
                    content
                        .replace(tag, |_: &regex::Captures| format!("content=\"{escaped}\""))
                        .into_owned()
                } else {
                    tag.replacen("<meta", &format!("<meta content=\"{escaped}\""), 1)
                }
            })
            .into_owned();
    } else {
        insert_before_metadata_end(
            text,
            &format!("<meta name=\"{name}\" content=\"{escaped}\"/>"),
        );
    }
}

/// Write `metadata` into OPF text. Only non-empty values are written.
///
/// Elements are replaced textually (not re-serialized) so the rest of the OPF stays
/// byte-for-byte as it was. The ISBN replaces only identifiers that already hold an
/// ISBN; a book's own unique identifier (often a UUID) is never overwritten.
pub fn update_opf(opf: &str, metadata: &Extracted) -> String {
    let mut text = opf.to_string();
    let simple = [
        ("title", &metadata.title),
        ("creator", &metadata.author),
        ("publisher", &metadata.publisher),
        ("date", &metadata.published_at),
        ("language", &metadata.language),
        ("description", &metadata.description),
    ];
    for (tag, value) in simple {
        if value.is_empty() {
            continue;
        }
        let pattern = element_pattern(tag);
        let escaped = xml_escape(value);
        if pattern.is_match(&text) {
            text = pattern
                .replace_all(&text, |caps: &regex::Captures| {
                    format!("{}{}{}", &caps[1], escaped, &caps[3])
                })
                .into_owned();
        } else {
            let name = dc_name(&text, tag);
            insert_before_metadata_end(&mut text, &format!("<{name}>{escaped}</{name}>"));
        }
    }
    if !metadata.isbn.is_empty() {
        let pattern = element_pattern("identifier");
        let escaped = xml_escape(&metadata.isbn);
        let mut replaced = false;
        text = pattern
            .replace_all(&text, |caps: &regex::Captures| {
                let opening = &caps[1];
                let is_isbn =
                    !normalize_isbn(&caps[2]).is_empty() || opening.to_lowercase().contains("isbn");
                if is_isbn {
                    replaced = true;
                    format!("{}{}{}", opening, escaped, &caps[3])
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
        if !replaced {
            let name = dc_name(&text, "identifier");
            let scheme = if text.contains("xmlns:opf=") {
                " opf:scheme=\"ISBN\""
            } else {
                ""
            };
            insert_before_metadata_end(&mut text, &format!("<{name}{scheme}>{escaped}</{name}>"));
        }
    }
    if !metadata.series.is_empty() {
        set_meta(&mut text, "calibre:series", &metadata.series);
        if !metadata.series_index.is_empty() {
            set_meta(&mut text, "calibre:series_index", &metadata.series_index);
        }
    }
    text
}

/// Rewrite the OPF inside the EPUB if `desired` differs from the file. Every other
/// entry is copied raw (compressed bytes untouched, `mimetype` stays first and stored).
pub fn consolidate(path: &Path, desired: &Extracted) -> Result<bool> {
    let current = extract(path)?;
    if !differs(&current, desired) {
        return Ok(false);
    }
    let mut archive = open(path)?;
    let (_, opf_path) = package(&mut archive)?;
    atomic_rewrite(path, |temp| {
        let mut writer = ZipWriter::new(temp);
        for index in 0..archive.len() {
            let entry = archive
                .by_index_raw(index)
                .map_err(|e| Error::other(e.to_string()))?;
            if entry.name().map_err(|e| Error::other(e.to_string()))? != opf_path.as_str() {
                writer
                    .raw_copy_file(entry)
                    .map_err(|e| Error::other(e.to_string()))?;
                continue;
            }
            let method = entry.compression();
            let modified = entry.last_modified();
            drop(entry);
            let mut data = Vec::new();
            archive
                .by_index(index)
                .map_err(|e| Error::other(e.to_string()))?
                .read_to_end(&mut data)?;
            let updated = update_opf(&String::from_utf8_lossy(&data), desired);
            let mut options = SimpleFileOptions::default().compression_method(method);
            if let Some(modified) = modified {
                options = options.last_modified_time(modified);
            }
            writer
                .start_file(opf_path.as_str(), options)
                .map_err(|e| Error::other(e.to_string()))?;
            writer.write_all(updated.as_bytes())?;
        }
        writer.finish().map_err(|e| Error::other(e.to_string()))?;
        Ok(())
    })?;
    Ok(true)
}
