use super::*;
use syl_session::{AnalysisHost, DocumentUri, DocumentVersion};

const SOURCE: &str = "cell Top(a: in Bit, y: out Bit) { y := a }\n";

fn snapshot(source: &str) -> AnalysisSnapshot {
    let mut host = AnalysisHost::new();
    host.open_document(
        DocumentUri::new("untitled:syl/main"),
        source.into(),
        DocumentVersion::new(1),
    );
    let snapshot = host.snapshot().unwrap();
    assert!(snapshot.semantic_diagnostics().is_empty());
    snapshot
}

#[test]
fn validation_renders_against_the_current_snapshot_without_reading_destinations() {
    let current = snapshot(SOURCE);
    let stale = snapshot(&format!("{SOURCE}// A source-only change\n"));
    let backend = SystemVerilogBackend::new();
    let options = EmitOptions::new().with_source_comments(true);
    let sources = current.source_map();
    let lookup = SourceLookup(sources);
    let top = current.hwir().unwrap();
    let split = backend
        .emit_top_files_with_options(top, "Top", &options, Some(&lookup))
        .unwrap();
    let combined = backend
        .emit_mapped_with_options(top, None, &options, Some(&lookup))
        .unwrap();
    for (artifact, path, selected) in [
        (
            Artifact::Split(&split),
            Some(Path::new("never-written/output")),
            true,
        ),
        (
            Artifact::Combined(&combined),
            Some(Path::new("never-written/file.sv")),
            false,
        ),
        (Artifact::Combined(&combined), None, false),
    ] {
        let json = artifact.json(sources, path, selected, true).unwrap();
        let mut map: RtlMap = serde_json::from_str(&json).unwrap();
        map.validate(&current).unwrap();
        assert!(map.validate(&stale).unwrap_err().contains("stale"));
        map.modules[0].symbols[0].generated.start_byte += 1;
        assert!(map.validate(&current).is_err());
        map.modules[0].symbols[0].generated.start_byte -= 1;
        map.modules[0].uri = Some("file:///untrusted.sv".into());
        assert!(map.validate(&current).is_err());
        map.schema_version = VERSION + 1;
        assert!(map.validate(&current).unwrap_err().contains("unsupported"));
    }
}

#[test]
fn offsets_are_utf8_bytes_and_editor_ranges_are_utf16() {
    let text = Text::new(SourceId::new(1), "file:///source.syl", "start\r\n漢😀x");
    let offset = text.text().len() - 1;
    let span = location(&text, offset, offset + 1);
    assert_eq!(span.start_byte, 14);
    assert_eq!(
        span.range.start,
        Position {
            line: 1,
            character: 3
        }
    );
    assert_eq!(
        span.range.end,
        Position {
            line: 1,
            character: 4
        }
    );
}
