//! Decode WebDAV multistatus and S3 ListObjectsV2 responses.
use crate::error::AppError;
use quick_xml::{escape::resolve_predefined_entity, events::Event, Reader};
use std::collections::BTreeSet;

fn invalid() -> AppError {
    AppError::Message("Invalid cloud directory listing".into())
}

fn too_many() -> AppError {
    AppError::Message("Too many session sync devices".into())
}

// quick-xml emits entity references separately from the surrounding text.
fn read_value(reader: &mut Reader<&[u8]>) -> Result<String, AppError> {
    let mut value = String::new();
    loop {
        match reader.read_event().map_err(|_| invalid())? {
            Event::Text(t) => value.push_str(&t.decode().map_err(|_| invalid())?),
            Event::CData(t) => value.push_str(&t.decode().map_err(|_| invalid())?),
            Event::GeneralRef(r) => match r.resolve_char_ref().map_err(|_| invalid())? {
                Some(c) => value.push(c),
                None => {
                    let entity = r.decode().map_err(|_| invalid())?;
                    value.push_str(resolve_predefined_entity(&entity).ok_or_else(invalid)?);
                }
            },
            Event::Comment(_) | Event::PI(_) => {}
            Event::End(_) => return Ok(value),
            _ => return Err(invalid()),
        }
    }
}

// DAV hrefs can be absolute URLs, absolute paths or bare names. Proxies can
// rewrite the path above indexes/, so only use the immediate parent and leaf.
fn href_name(href: &str) -> Option<&str> {
    let path = href.trim().split(['?', '#']).next()?;
    match path.rsplit_once('/') {
        Some((parent, name)) if parent.rsplit('/').next() == Some("indexes") => Some(name),
        None => Some(path),
        _ => None,
    }
}

pub(super) fn names(
    bytes: &[u8],
    tag: &[u8],
    prefix: Option<&str>,
    max: usize,
) -> Result<Vec<String>, AppError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().expand_empty_elements = true;
    let (root, entry): (&[u8], &[u8]) = match tag {
        b"href" => (b"multistatus", b"response"),
        b"Key" => (b"ListBucketResult", b"Contents"),
        _ => return Err(invalid()),
    };
    let mut depth = 0;
    let mut complete = false;
    let mut values = BTreeSet::new();
    loop {
        match reader.read_event().map_err(|_| invalid())? {
            Event::Start(t) if !complete => match (depth, t.local_name().as_ref()) {
                (0, name) if name == root => depth = 1,
                (0, _) => return Err(invalid()),
                (1, name) if name == entry => depth = 2,
                (1, b"IsTruncated") if tag == b"Key" => match read_value(&mut reader)?.trim() {
                    "false" | "0" => {}
                    "true" | "1" => return Err(too_many()),
                    _ => return Err(invalid()),
                },
                (2, name) if name == tag => {
                    let value = read_value(&mut reader)?;
                    let name = match prefix {
                        Some(prefix) => value.strip_prefix(prefix),
                        None => href_name(&value),
                    };
                    if let Some(name) = name.filter(|s| s.ends_with(".bin") && !s.contains('/')) {
                        values.insert(name.to_owned());
                        if values.len() > max {
                            return Err(too_many());
                        }
                    }
                }
                _ => {
                    // In particular, lock and owner properties can contain their own hrefs.
                    reader.read_to_end(t.name()).map_err(|_| invalid())?;
                }
            },
            Event::End(_) => {
                depth -= 1;
                complete = depth == 0;
            }
            Event::Decl(_) | Event::Comment(_) | Event::PI(_) => {}
            Event::Text(t) if t.iter().all(u8::is_ascii_whitespace) => {}
            Event::Eof if complete => return Ok(values.into_iter().collect()),
            // A partial listing must never look like an empty store on first upload.
            _ => return Err(invalid()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::names;

    #[test]
    fn webdav_counts_only_distinct_direct_index_files() {
        let xml = br#"<d:multistatus xmlns:d="DAV:">
            <d:response><d:href>/indexes</d:href></d:response>
            <d:response><d:href>https://dav.example/a&amp;b/indexes/a.bin?x=1</d:href>
                <d:propstat><d:prop><d:href>/indexes/b.bin</d:href></d:prop></d:propstat>
            </d:response>
            <d:response><d:href>/indexes/a.bin</d:href></d:response>
            <d:response><d:href>/indexes/sub/c.bin</d:href></d:response>
        </d:multistatus>"#;
        assert_eq!(names(xml, b"href", None, 1).unwrap(), ["a.bin"]);
        assert!(names(xml, b"href", None, 0).is_err());
    }

    #[test]
    fn s3_matches_the_whole_decoded_key_and_rejects_partial_pages() {
        let xml = br#"<ListBucketResult>
            <Contents><Key>a&amp;b/indexes/&#97;.bin</Key></Contents>
            <Contents><Key><![CDATA[a&b/indexes/b.bin]]></Key></Contents>
            <Contents><Key>a&amp;b/indexes/sub/c.bin</Key></Contents>
            <IsTruncated>false</IsTruncated>
        </ListBucketResult>"#;
        let prefix = Some("a&b/indexes/");
        assert_eq!(names(xml, b"Key", prefix, 2).unwrap(), ["a.bin", "b.bin"]);
        assert!(names(xml, b"Key", prefix, 1).is_err());
        for invalid in [
            "<ListBucketResult><IsTruncated> 1 </IsTruncated></ListBucketResult>",
            "<ListBucketResult><Contents><Key>a&amp;b/indexes/a.bin</Key></Contents>",
            "<Error><Code>AccessDenied</Code></Error>",
            "",
        ] {
            assert!(names(invalid.as_bytes(), b"Key", prefix, 2).is_err());
        }
    }
}
