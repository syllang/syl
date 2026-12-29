use super::*;
use crate::source_map::sha256;

#[test]
fn durable_links_preserve_utf16_ranges_and_only_embed_bundled_text_once() {
    const LIBRARY: &str = "// 猫 🐈\r\nsignal temp: Bit";
    let uri = format!("syl-std:///{}/logic.syl", sha256(LIBRARY.as_bytes()));
    let mut sources = SourceMap::new();
    let library = sources.add_embedded_file("file:///temporary/std/logic.syl", &uri, LIBRARY);
    let private = sources.add_file("syl-std:///private.syl", "hidden overlay bytes");
    let start = LIBRARY.find("temp").unwrap();
    let mut files = BTreeMap::new();
    for _ in 0..2 {
        let link = Source::resolve(
            &sources,
            Span::new_in(library, start, start + 4),
            &mut files,
        )
        .unwrap();
        assert_eq!(link.location.uri, uri);
        assert_eq!(link.location.range.start.line, 1);
        assert_eq!(link.location.range.start.character, 7);
        assert_eq!(link.sha256, sha256(LIBRARY.as_bytes()));
    }
    assert_eq!(files.len(), 1);
    assert_eq!(files[&library].embedded_text.as_deref(), Some(LIBRARY));
    let link = Source::resolve(&sources, Span::new_in(private, 0, 6), &mut files).unwrap();
    assert_eq!(link.location.uri, "syl-std:///private.syl");
    assert!(files[&private].embedded_text.is_none());
    let json = serde_json::to_string(&files.into_values().collect::<Vec<_>>()).unwrap();
    assert_eq!(json.matches("embedded_text").count(), 1);
    assert!(!json.contains("temporary"));
    assert!(!json.contains("hidden overlay bytes"));
}
