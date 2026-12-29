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

#[test]
fn generated_ascii_map_uses_direct_byte_columns_for_every_field() {
    use std::fmt::Write;

    let mut text = String::from("bundle Packet {");
    let mut fields = String::new();
    for i in 0..4_000 {
        write!(text, "x{i}:Bit, ").unwrap();
        write!(fields, "x{}:1, ", 3_999 - i).unwrap();
    }
    text.push_str("}\n");
    let line_start = text.len();
    write!(text, "map f()->Packet = Packet {{{fields}}}").unwrap();

    let file = SourceFile::new(SourceId::new(0), "flat.syl", text);
    assert!(file.checkpoints.is_empty());
    for (column, _) in file.text()[line_start..].match_indices('x') {
        let byte = line_start + column;
        let span = Span::new_in(file.id(), byte, byte + 1);
        let range = file.utf16_range(span).unwrap();
        assert_eq!(range.start, SourcePosition::new(1, column));
        assert_eq!(range.end, SourcePosition::new(1, column + 1));
        assert_eq!(file.byte_offset_for_utf16_position(range.start), byte);
    }
}

#[test]
fn unicode_checkpoints_stay_sparse_and_start_on_scalar_boundaries() {
    let chunk = format!("{}💡", "x".repeat(UTF16_STRIDE - 1));
    let file = SourceFile::new(SourceId::new(0), "wide.syl", chunk.repeat(64));
    assert_eq!(file.checkpoints.len(), 64);
    let end = SourcePosition::new(0, 64 * (UTF16_STRIDE + 1));
    assert_eq!(file.utf16_position(usize::MAX), end);
    assert_eq!(file.byte_offset_for_utf16_position(end), file.text().len());
    let half = SourcePosition::new(0, end.character - 1);
    assert_eq!(file.byte_offset_for_utf16_position(half), file.text().len());
    for (i, point) in file.checkpoints.iter().enumerate() {
        assert_eq!(point.byte, i * chunk.len());
        assert_eq!(point.column, i * (UTF16_STRIDE + 1));
    }
}

#[test]
fn mixed_lines_cover_every_byte_and_utf16_column_in_both_directions() {
    let wide = "aé中💡e\u{301}".repeat(257);
    let text = format!("\r\n{wide}\r\n\n{}\n{wide}\n🚲\n", "x".repeat(512));
    let file = SourceFile::new(SourceId::new(1), "mixed.syl", text);
    let offset =
        |line, column| file.byte_offset_for_utf16_position(SourcePosition::new(line, column));
    let (mut line, mut column) = (0, 0);
    for (byte, ch) in file.text().char_indices() {
        let position = SourcePosition::new(line, column);
        assert_eq!(offset(line, column), byte);
        for raw in byte..byte + ch.len_utf8() {
            assert_eq!(file.utf16_position(raw), position, "at byte {raw}");
        }
        if ch.len_utf16() == 2 {
            assert_eq!(offset(line, column + 1), byte + ch.len_utf8());
        }
        if ch == '\n' {
            assert_eq!(offset(line, usize::MAX), byte);
            line += 1;
            column = 0;
        } else {
            column += ch.len_utf16();
        }
    }
    let end = SourcePosition::new(line, column);
    assert_eq!(file.utf16_position(file.text().len()), end);
    assert_eq!(file.utf16_position(usize::MAX), end);
    assert_eq!(offset(line, usize::MAX), file.text().len());
    assert_eq!(offset(usize::MAX, 0), file.text().len());
    assert_eq!(file.utf16_range(Span::new(0, 1)), None);
}
