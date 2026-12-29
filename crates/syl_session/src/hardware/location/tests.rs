use super::SourceLocation;
use serde_json::json;
use syl_span::{SourceMap, Span};

#[test]
fn locations_use_snapshot_uris_and_half_open_utf16_ranges() {
    let mut map = SourceMap::new();
    let id = map.add_file("untitled:syl/設計", "a🦀\r\n標記");
    let location = SourceLocation::from_span(&map, Span::new_in(id, 5, 10)).unwrap();
    assert_eq!(
        serde_json::to_value(location).unwrap(),
        json!({
            "uri": "untitled:syl/設計",
            "range": {
                "start": {"line": 0, "character": 3},
                "end": {"line": 1, "character": 1}
            },
            "byte_start": 5,
            "byte_end": 10
        })
    );
    for span in [
        Span::default(),
        Span::new_in(id, 3, 5),
        Span::new_in(id, 10, 7),
        Span::new_in(id, 7, usize::MAX),
    ] {
        assert_eq!(SourceLocation::from_span(&map, span), None);
    }
}
