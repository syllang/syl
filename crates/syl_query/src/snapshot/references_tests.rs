use super::*;

#[test]
fn imported_type_annotations_navigate_to_the_other_file() {
    use crate::AnalysisQueries;
    let types = "bundle Packet { data: Bit }\n";
    let user = "use types.Packet\nbundle Frame { payload: Packet }\ncell Top(pkt: in Packet) {}\n";
    let (snapshot, uris) = workspace(&[("types", types), ("app", user)]);
    for needle in ["Packet }", "Packet)"] {
        let target = snapshot
            .definition_at(&uris[1], position(user, needle))
            .unwrap();
        assert_eq!(target.uri, uris[0], "{needle}");
        assert_eq!(target.range.start, SourcePosition::new(0, 0));
    }
}

#[test]
fn cross_package_definitions_imports_and_named_ports_are_exact() {
    let util = "const WIDTH = 8; bundle Word { bits: UInt<WIDTH> } fn helper(x: nat) -> nat { x } extern cell Sub(x: in Bit)
";
    let app = "use util.WIDTH; use util.Word; use util.helper; use util.Sub; cell Top(x: in Bit, data: in Word) { signal a: UInt<WIDTH>; place Sub(x: x); } const A = helper(1);";
    let (s, uris) = workspace(&[("util", util), ("app", app)]);
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    for (name, marker, count) in [
        ("WIDTH", "WIDTH =", 4),
        ("Word", "Word {", 3),
        ("helper", "helper(x", 3),
        ("Sub", "Sub(x", 3),
    ] {
        let p = position(util, marker);
        let refs = s.references_at(&uris[0], p, true);
        assert_eq!(refs.len(), count, "{name}: {refs:?}");
        assert!(refs.iter().all(|loc| source_at(&s, loc) == name));
        assert_eq!(s.references_at(&uris[0], p, false).len(), count - 1);
        let edit = s
            .rename_at(&uris[0], p, &format!("New{name}"))
            .unwrap()
            .unwrap();
        assert_eq!(edit.changes.values().map(Vec::len).sum::<usize>(), count);
        let use_pos = position(app, &format!("{name};"));
        assert_eq!(
            s.prepare_rename_at(&uris[1], use_pos).unwrap().placeholder,
            name
        );
    }
    let port = position(util, "x: in");
    let refs = s.references_at(&uris[0], port, true);
    assert_eq!(refs.len(), 2, "{refs:?}");
    assert!(refs.iter().all(|loc| source_at(&s, loc) == "x"));
    let named = position(app, "x: x");
    assert_eq!(s.references_at(&uris[1], named, true), refs);
    let edits = s.rename_at(&uris[1], named, "input").unwrap().unwrap();
    assert_eq!(edits.changes.values().map(Vec::len).sum::<usize>(), 2);
}

#[test]
fn registers_generics_and_shadowed_locals_keep_identity() {
    let text = "cell C<W: nat>(x: in UInt<W>, y: out UInt<W>) { reg r: UInt<W>; next r := x; y := r; } fn f(x: nat) -> nat { let a = x; { let a = 2; a }; a }";
    let (s, uri) = snapshot(text);
    let refs = s.references_at(&uri, position(text, "r: UInt"), true);
    assert_eq!(refs.len(), 3, "{refs:?}");
    assert!(refs.iter().all(|loc| source_at(&s, loc) == "r"));
    assert_eq!(s.references_at(&uri, position(text, "r :="), true), refs);
    let generics = s.references_at(&uri, position(text, "W: nat"), true);
    assert_eq!(generics.len(), 4, "{generics:?}");
    let outer = s.references_at(&uri, position(text, "a = x"), true);
    let inner = s.references_at(&uri, position(text, "a = 2"), true);
    assert_eq!(outer.len(), 2, "{outer:?}");
    assert_eq!(inner.len(), 2, "{inner:?}");
    assert!(outer.iter().all(|r| !inner.contains(r)));
}

#[test]
fn rename_rejects_capture_import_collisions_and_non_symbols() {
    let util = "const original = 1; const duplicate = 2;";
    let app = "use util.original; const occupied = 3; fn f() -> nat { original }";
    let (s, uris) = workspace(&[("util", util), ("app", app)]);
    let p = position(util, "original");
    assert!(s.rename_at(&uris[0], p, "duplicate").is_err());
    assert!(s.rename_at(&uris[0], p, "occupied").is_err());
    assert!(
        s.rename_at(&uris[0], p, "original")
            .unwrap()
            .unwrap()
            .changes
            .is_empty()
    );
    let text = "const existing = 1; fn f(x: nat) -> nat { let value = existing; value } // value\n";
    let (s, uri) = snapshot(text);
    assert!(
        s.rename_at(&uri, position(text, "value ="), "existing")
            .is_err()
    );
    for marker in ["const", "nat", "1;", "// value"] {
        assert!(
            s.prepare_rename_at(&uri, position(text, marker)).is_none(),
            "{marker}"
        );
    }
    let comment = SourcePosition::new(0, text.find("// value").unwrap() + 4);
    assert!(s.prepare_rename_at(&uri, comment).is_none());
    let text = "bundle B { x: Bit } fn method(this self: B) -> nat { 1 }";
    let (s, uri) = snapshot(text);
    assert!(s.prepare_rename_at(&uri, position(text, "this")).is_none());
}

#[test]
fn importing_another_symbol_with_new_name_is_a_collision() {
    let (s, uris) = workspace(&[
        ("one", "const Original = 1;"),
        ("two", "const Taken = 2;"),
        (
            "app",
            "use one.Original; use two.Taken; const C = Original;",
        ),
    ]);
    assert!(
        s.rename_at(&uris[0], SourcePosition::new(0, 6), "Taken")
            .is_err()
    );
}

#[test]
fn structured_members_keep_identity_across_packages() {
    use crate::AnalysisQueries;
    let types = "bundle Packet { data: Bit, tag: Bit }\nstruct Pair { left: nat, right: nat }\ninterface Pipe<T> { data: T, flag: Bit, view sink { in data, out flag } view source { out data, in flag } }\nenum State { Idle, Busy }";
    let user = "use types.Packet\nuse types.Pipe\nuse types.Pair\nuse types.State\ncell Top(pkt: in Packet, stream: in Pipe<Bit>.sink) { stream.flag := pkt.data and stream.data }\nfn part(pair: Pair) -> nat { pair.left }\nconst MODE = State.Idle";
    let (s, uris) = workspace(&[("types", types), ("app", user)]);
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    for (needle, decl, count, collision) in [
        ("data and", "data: Bit", 2, "tag"),
        ("data }", "data: T", 4, "flag"),
        ("left }", "left: nat", 2, "right"),
        ("sink)", "sink {", 2, "source"),
        ("Idle", "Idle,", 2, "Busy"),
    ] {
        let pos = position(user, needle);
        let d = s.definition_at(&uris[1], pos).unwrap();
        assert_eq!(d.uri, uris[0], "{needle}");
        assert_eq!(d.range.start, position(types, decl), "{needle}");
        let refs = s.references_at(&uris[1], pos, true);
        assert_eq!(refs.len(), count, "{needle}: {refs:?}");
        assert_eq!(s.references_at(&uris[0], position(types, decl), true), refs);
        let edit = s.rename_at(&uris[1], pos, "renamed").unwrap().unwrap();
        assert_eq!(edit.changes.values().map(Vec::len).sum::<usize>(), count);
        assert!(s.rename_at(&uris[1], pos, collision).is_err());
    }
}

#[test]
fn generic_placement_label_targets_formal_instead_of_result() {
    use crate::AnalysisQueries;
    let lib = "cell Foo<W: nat>(input_word: in UInt<W>, choose: in Bit) -> res: UInt<W> { res := input_word }";
    let app = "use lib.Foo\ncell Top(count: in UInt<32>, valid: in Bit) -> value: UInt<32> { let inst = place Foo<32>(input_word: count, choose: valid) value := inst }";
    let (s, uris) = workspace(&[("lib", lib), ("app", app)]);
    let pos = position(app, "choose:");
    let hover = s.hover_at(&uris[1], pos).unwrap();
    assert_eq!(hover.contents, "choose: in Bit");
    let d = s.definition_at(&uris[1], pos).unwrap();
    assert_eq!(d.uri, uris[0]);
    assert_eq!(d.range.start, position(lib, "choose:"));
    assert_eq!(s.references_at(&uris[1], pos, true).len(), 2);
    assert!(s.rename_at(&uris[1], pos, "input_word").is_err());
    let symbols = s.document_symbols(&uris[0]);
    assert_eq!(
        symbols[0]
            .children
            .iter()
            .filter(|s| s.name == "choose")
            .count(),
        1
    );
}

#[test]
fn structured_completions_survive_incomplete_expressions() {
    use crate::AnalysisQueries;
    let defs = "bundle Packet { data: Bit, tag: Bit }\nstruct Pair { left: nat, right: nat }\ninterface Pipe<T> { data: T, flag: Bit, view sink { in data, out flag } view source { out data, in flag } }\nenum State { Idle, Busy }\ncell Foo<W: nat>(word: in UInt<W>, choose: in Bit) {}\n";
    for (body, wanted) in [
        (
            "cell Top(pkt: in Packet) { let a = pkt.$ }",
            vec!["data", "tag"],
        ),
        (
            "fn part(pair: Pair) -> nat { pair.$ }",
            vec!["left", "right"],
        ),
        (
            "cell Top(stream: in Pipe<Bit>.sink) { let a = stream.$ }",
            vec!["data", "flag"],
        ),
        (
            "cell Top(stream: in Pipe<Bit>.$) {}",
            vec!["sink", "source"],
        ),
        ("const M = State.$", vec!["Idle", "Busy"]),
        ("cell Top() { place Foo<8>(word: 0, $) }", vec!["choose"]),
        ("cell Top() { inplace Foo<8>($", vec!["word", "choose"]),
    ] {
        let input = format!("{defs}{body}");
        let pos = position(&input, "$");
        let (s, uri) = snapshot(&input.replace('$', ""));
        let items = s.completions_at(&uri, pos).items;
        assert_eq!(
            items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            wanted,
            "{body}: {items:?}"
        );
        if body.contains("stream.$") {
            assert!(items[0].detail.as_deref().unwrap().contains("read"));
            assert!(items[1].detail.as_deref().unwrap().contains("write"));
        }
        if body.contains("place") {
            assert_eq!(
                items.last().unwrap().insert_text.as_deref(),
                Some("choose: ")
            );
        }
    }
}

#[test]
fn enum_pattern_references_follow_the_scrutinee_and_preserve_the_dot() {
    use crate::AnalysisQueries;
    let types = "enum State { Idle, Busy }\nenum Mode { Idle, Active }";
    let app = "use types.State\nuse types.Mode\nmap ready(s: State) -> Bit = match s { .Idle => 1, .State.Busy => 0 }\nmap active(m: Mode) -> Bit = match m { .Idle => 0, .Active => 1 }";
    let (s, uris) = workspace(&[("types", types), ("app", app)]);
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    assert_eq!(
        s.definition_at(&uris[1], position(app, "Busy => 0"))
            .unwrap()
            .range
            .start,
        position(types, "Busy }")
    );
    let decl = position(types, "Idle, Busy");
    let use_pos = position(app, "Idle => 1");
    let refs = s.references_at(&uris[0], decl, true);
    assert_eq!(refs.len(), 2, "{refs:?}");
    assert!(refs.iter().all(|loc| source_at(&s, loc) == "Idle"));
    assert_eq!(s.references_at(&uris[1], use_pos, true), refs);
    assert_eq!(
        s.definition_at(&uris[1], use_pos).unwrap().range.start,
        decl
    );
    let edit = s.rename_at(&uris[1], use_pos, "Waiting").unwrap().unwrap();
    assert_eq!(edit.changes[&uris[1]].len(), 1);
    assert_eq!(edit.changes[&uris[1]][0].range.start, use_pos);
}

#[test]
fn aggregate_keys_are_references_to_their_own_fields() {
    let types = "bundle Packet { data: Bit }";
    let app = "use types.Packet\ncell Build(data: in Bit) -> pkt: Packet { pkt := Packet { data: data } }";
    let (s, uris) = workspace(&[("types", types), ("app", app)]);
    let decl = position(types, "data:");
    let key = position(app, "data: data");
    let refs = s.references_at(&uris[0], decl, true);
    assert_eq!(refs.len(), 2, "{refs:?}");
    assert_eq!(s.references_at(&uris[1], key, true), refs);
    assert!(refs.iter().any(|loc| loc.range.start == key));
}

#[test]
fn placement_completion_binds_positional_arguments_in_source_order() {
    use crate::AnalysisQueries;
    for keyword in ["place", "inplace"] {
        for (args, remaining) in [
            ("x, $", vec!["b", "c"]),
            ("c: x, x, $", vec!["b"]),
            ("a: x, x, $", vec!["c"]),
            ("x, b$, c: x", vec!["b"]),
            ("$, c: x", vec!["a", "b"]),
            ("x, $, b: x", vec!["c"]),
            ("other(a: x, b: x), $", vec!["b", "c"]),
            ("other<Bit, Bit>(x, x), c: x, $", vec!["b"]),
            ("Pair { a: x, b: x }, x, $", vec!["c"]),
            ("x, x, x, $", vec![]),
        ] {
            let text = format!(
                "cell Foo(a: in Bit, b: in Bit, c: in Bit) {{}}\ncell Top(x: in Bit) {{ {keyword} Foo({args}) }}"
            );
            let cursor = position(&text, "$");
            let (s, uri) = snapshot(&text.replace('$', ""));
            let items = s.completions_at(&uri, cursor).items;
            assert_eq!(
                items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
                remaining,
                "{text}: {items:?}"
            );
        }
    }
}

#[test]
fn bundle_update_completion_and_rename_follow_the_base() {
    use crate::AnalysisQueries;
    let defs = "bundle Flags { fault: Bit, valid: Bit } bundle Row { flags: Flags, done: Bit } ";
    for (body, wanted) in [
        (
            "map m(row: Row) -> Row = update(row, done: 1, $)",
            vec!["flags"],
        ),
        (
            "map m(row: Row) -> Row = update(row, flags.$)",
            vec!["fault", "valid"],
        ),
        (
            "map m(row: Row) -> Row = update(row, flags.valid: 1, flags.$)",
            vec!["fault"],
        ),
    ] {
        let input = format!("{defs}{body}");
        let pos = position(&input, "$");
        let (s, uri) = snapshot(&input.replace('$', ""));
        let items = s.completions_at(&uri, pos).items;
        assert_eq!(
            items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            wanted,
            "{body}"
        );
    }
    let input =
        format!("{defs}map m(row: Row, fault: Bit) -> Row = update(row, flags . fault: fault)");
    let (s, uri) = snapshot(&input);
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    for (decl, label) in [
        ("fault: Bit, valid", "fault: fault"),
        ("flags: Flags", "flags ."),
    ] {
        let refs = s.references_at(&uri, position(&input, decl), true);
        assert_eq!(refs.len(), 2, "{refs:?}");
        assert_eq!(refs, s.references_at(&uri, position(&input, label), true));
        let edit = s
            .rename_at(&uri, position(&input, label), "replacement")
            .unwrap()
            .unwrap();
        assert_eq!(edit.changes.values().map(Vec::len).sum::<usize>(), 2);
    }
}

#[test]
fn assembly_endpoints_on_generic_placements_edit_port_and_call() {
    use crate::AnalysisQueries;
    let child = "cell Pass<W: nat>(x: in UInt<W>, y: out UInt<W>) { y := x }";
    let top = "use child.Pass\n@assembly()\n@offer(k, stage.y)\n@request(k, result)\ncell Top(a: in UInt<8>, result: out UInt<8>) { signal b: UInt<8>\n let stage = place Pass<8>(x: a, y: b) }";
    let (s, uris) = workspace(&[("child", child), ("top", top)]);
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    let p = position(top, "y)");
    let def = s.definition_at(&uris[1], p).unwrap();
    assert_eq!(def.uri, uris[0]);
    assert_eq!(def.range.start, position(child, "y: out"));
    let edits = s.rename_at(&uris[1], p, "payload").unwrap().unwrap();
    assert_eq!(edits.changes[&uris[0]].len(), 2);
    assert_eq!(edits.changes[&uris[1]].len(), 2);
    let completion = s.completions_at(&uris[1], p);
    assert_eq!(
        completion
            .items
            .iter()
            .map(|i| i.label.as_str())
            .collect::<Vec<_>>(),
        ["y"]
    );
    let placement = position(top, "stage.y");
    assert_eq!(
        s.definition_at(&uris[1], placement).unwrap().range.start,
        position(top, "stage =")
    );
    assert_eq!(s.references_at(&uris[1], placement, true).len(), 2);
}

#[test]
fn assembly_endpoints_follow_positional_arguments_and_named_policies() {
    use crate::AnalysisQueries;
    let text = "struct Policy { capacity: nat, rank: nat }
const shared = Policy { capacity: 1, rank: 0 }
cell Pass(x: in Bit, y: out Bit) { y := x }
@assembly()
@offer(k, stage.y, shared)
@request(k, result)
cell Top(a: in Bit, result: out Bit) {
    signal b: Bit
    let stage = place Pass(a,b)
}";
    let (s, uri) = snapshot(text);
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    for (needle, decl, count) in [("y, shared", "y: out", 3), ("shared)", "shared =", 2)] {
        let p = position(text, needle);
        let def = s.definition_at(&uri, p).unwrap();
        assert_eq!(def.range.start, position(text, decl));
        let edits = s.rename_at(&uri, p, "fresh").unwrap().unwrap();
        assert_eq!(edits.changes[&uri].len(), count);
    }
}

#[test]
fn assembly_endpoints_follow_imported_predicate_references() {
    use crate::AnalysisQueries;
    let op = "map active(w: UInt<32>) -> Bit = (w and 0x7f) eq 0x0b";
    let top = "use op.active
@assembly()
@partition(active, word, active, 1)
@offer(k, valid)
@request(k, matched)
cell Top(word: in UInt<32>, matched: out Bit) { signal valid: Bit := custom(word) }
map custom(w: UInt<32>) -> Bit = (w and 0x7f) eq 0x2b";
    let (s, uris) = workspace(&[("op", op), ("top", top)]);
    let p = position(top, "active, 1");
    let def = s.definition_at(&uris[1], p).unwrap();
    assert_eq!(def.uri, uris[0]);
    assert_eq!(def.range.start, position(op, "active("));
    let edits = s.rename_at(&uris[1], p, "renamed").unwrap().unwrap();
    assert_eq!(edits.changes[&uris[0]].len(), 1);
    assert_eq!(edits.changes[&uris[1]].len(), 2);
    assert_eq!(edits.changes[&uris[1]][1].range.start, p);
    let port = position(top, "word, active");
    assert_eq!(
        s.definition_at(&uris[1], port).unwrap().range.start,
        position(top, "word: in")
    );
    assert_eq!(s.references_at(&uris[1], port, true).len(), 3);
}

#[test]
fn update_labels_instantiate_generic_fields_in_maps_and_cells() {
    use crate::AnalysisQueries;
    let source = "bundle Flags { ready: Bit, fault: Bit }
bundle Entry<W: nat, X> { tag: UInt<W>, flags: X }
map changed<W: nat>(v: Entry<W, Flags>) -> Entry<W, Flags> =
    update(v, flags.ready: v.flags.fault, flags.fault: v.flags.ready)
cell T<W: nat>(v: in Entry<W, Flags>) -> result: Entry<W, Flags> {
    result := update(changed<W>(v), flags.ready: 1, flags.fault: 0)
}";
    let (s, uri) = snapshot(source);
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    let declaration = position(source, "ready: Bit");
    let refs = s.references_at(&uri, declaration, true);
    assert_eq!(refs.len(), 4, "{refs:?}");
    for marker in ["ready: v.flags", "ready: 1"] {
        let label = position(source, marker);
        assert_eq!(
            s.definition_at(&uri, label).unwrap().range.start,
            declaration
        );
        assert_eq!(s.references_at(&uri, label, true), refs);
        let rename = s.rename_at(&uri, label, "accepted").unwrap().unwrap();
        assert_eq!(rename.changes.values().map(Vec::len).sum::<usize>(), 4);
        let items = s.completions_at(&uri, label).items;
        assert_eq!(
            items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            ["ready"]
        );
    }
}

#[test]
fn assembly_port_and_bundle_update_with_the_same_name_have_separate_edits() {
    use crate::AnalysisQueries;
    let child = r#"
        bundle Row { done: Bit }
        cell Complete(data: in Row, done: out Row) {
            done := update(data, done: 1)
        }
    "#;
    let root = r#"
        use child.Row
        use child.Complete
        @assembly()
        @offer(done, unit.done)
        @request(done, result)
        cell Top(data: in Row, result: out Row) {
            signal updated: Row
            let unit = place Complete(data: data, done: updated)
        }
    "#;
    let (s, uris) = workspace(&[("child", child), ("root", root)]);
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    let arg = position(child, "done: 1");
    let port = position(root, "done)");
    let field = s.definition_at(&uris[0], arg).unwrap();
    let output = s.definition_at(&uris[1], port).unwrap();
    assert_eq!(field.range.start, position(child, "done: Bit"));
    assert_eq!(output.range.start, position(child, "done: out"));
    let field_edit = s.rename_at(&uris[0], arg, "flag").unwrap().unwrap();
    assert_eq!(field_edit.changes.len(), 1);
    assert_eq!(field_edit.changes[&uris[0]].len(), 2);
    let port_edit = s.rename_at(&uris[1], port, "payload").unwrap().unwrap();
    assert_eq!(port_edit.changes[&uris[0]].len(), 2);
    let mut positions = port_edit.changes[&uris[1]]
        .iter()
        .map(|e| e.range.start)
        .collect::<Vec<_>>();
    positions.sort_by_key(|p| (p.line, p.character));
    assert_eq!(positions, [port, position(root, "done: updated")]);
}
