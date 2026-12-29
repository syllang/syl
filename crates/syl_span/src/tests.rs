use super::*;

#[test]
fn embedded_identity_is_explicit_and_preserves_live_ranges() {
    let mut map = SourceMap::new();
    let uri = "file:///temp/syl-std-live/module.syl";
    let artifact = "syl-std:///snapshot/module.syl";
    let text = "// 🍐\ncell Module() {}";
    let ordinary = map.add_file(uri, text);
    let embedded = map.add_embedded_file(uri, artifact, text);
    let overlay = map.add_file(artifact, "private editor contents");
    let saved = map.clone();
    let file = saved.file(embedded).unwrap();
    assert_eq!(file.uri(), uri);
    assert_eq!(file.artifact_uri(), artifact);
    assert_eq!(file.embedded_text(), Some(text));
    let position = |id| saved.utf16_range(Span::new_in(id, 3, 7)).unwrap();
    assert_eq!(position(embedded), position(ordinary));
    for id in [ordinary, overlay] {
        let file = saved.file(id).unwrap();
        assert_eq!(file.artifact_uri(), file.uri());
        assert_eq!(file.embedded_text(), None);
    }
}

#[test]
fn empty_file_utf16_range_maps_to_origin() {
    let file = SourceFile::new(SourceId::new(7), "empty.syl", "");
    let span = Span::new_in(file.id(), 0, 0);

    let range = file
        .utf16_range(span)
        .expect("empty-file span with matching source must still resolve");

    assert_eq!(range.start, SourcePosition::new(0, 0));
    assert_eq!(range.end, SourcePosition::new(0, 0));
}

#[test]
fn empty_file_clamps_any_offset_to_origin() {
    let file = SourceFile::new(SourceId::new(8), "empty.syl", "");
    let span = Span::new_in(file.id(), 12, 34);

    let range = file
        .utf16_range(span)
        .expect("empty-file span with matching source must still resolve");

    assert_eq!(range.start, SourcePosition::new(0, 0));
    assert_eq!(range.end, SourcePosition::new(0, 0));
}
