use super::*;
use serde_json::json;

// Verilator 5.053 omits empty names and child lists from its JSON tree.
fn tree() -> Value {
    json!({
        "modulesp": [{"type":"MODULE", "name":"Vendor", "stmtsp":[
            {"type":"VAR","name":"W","varType":"GPARAM","dtypep":"t",
             "valuep":[{"type":"CONST","name":"1'h1"}]},
            {"type":"VAR","name":"clk","direction":"INPUT","dtypep":"t"},
            {"type":"VAR","name":"x","direction":"NONE","valuep":[{"type":"NOT"}]},
            {"type":"ASSIGNW"},
            {"type":"GENBLOCK","itemsp":[{"type":"ALWAYS","sentreep":[{
                "sensesp":[{"edgeType":"POS","sensp":[{"type":"VARREF","name":"clk"}]}]
            }],"stmtsp":[{"type":"ASSIGNDLY"}]}]}
        ]}],
        "miscsp":[{"typesp":[{"type":"BASICDTYPE","addr":"t","keyword":"logic"}]}]
    })
}

fn decode_tree(tree: &Value) -> Result<Abi> {
    decode_with_metadata(tree, br#"{"files":{"x":{"filename":"ip.sv"}}}"#)
}

fn decode_with_metadata(tree: &Value, metadata: &[u8]) -> Result<Abi> {
    let request = Request {
        module: "Vendor".into(),
        cell: "Adapter".into(),
        params: BTreeMap::new(),
        ports: BTreeMap::new(),
        clock: Some("clk".into()),
        reset: None,
        domain: None,
    };
    decode(
        &serde_json::to_vec(tree).unwrap(),
        metadata,
        &["ip.sv".into()],
        &request,
    )
}

#[test]
fn metadata_accepts_octal_utf8_without_reinterpreting_literal_backslashes() {
    let meta = br#"{"files":{"x":{"filename":"ip.sv","realpath":"root #\350\256\276\350\256\241/\\350/ip.sv"}}}"#;
    let json: Value = serde_json::from_slice(&metadata_json(meta)).unwrap();
    assert_eq!(json["files"]["x"]["realpath"], r"root #设计/\350/ip.sv");
    assert!(decode_with_metadata(&tree(), meta).is_ok());
    let standard = br#"{"files":{"x":{"filename":"ip.sv","realpath":"\\350/\u8bbe/ip.sv"}}}"#;
    assert!(matches!(metadata_json(standard), Cow::Borrowed(_)));
}

#[test]
fn octal_path_support_preserves_dependency_and_json_checks() {
    let extra = br#"{"files":{"x":{"filename":"ip.sv"},"y":{"filename":"other.sv","realpath":"\350\256\276/other.sv"}}}"#;
    let error = decode_with_metadata(&tree(), extra).err().unwrap();
    assert!(
        error
            .message
            .contains("unexpected SV dependency 'other.sv'")
    );
    for invalid in [r"\151", r"\x80", r"\400", r"\299", r"\2", r"\"] {
        let metadata =
            format!(r#"{{"files":{{"x":{{"filename":"ip.sv","realpath":"{invalid}"}}}}}}"#);
        assert!(decode_with_metadata(&tree(), metadata.as_bytes()).is_err());
    }
}

#[test]
fn anonymous_statements_and_initializers_preserve_clock_and_parameter_metadata() {
    let mut input = tree();
    let current = decode_tree(&input).unwrap();
    assert_eq!(current.parameters[0].name, "W");
    assert_eq!(current.parameters[0].value, "1");
    assert_eq!(current.ports[0].sv_name, "clk");
    assert_eq!(current.ports[0].syl_type, "Clock");

    input["modulesp"][0]["stmtsp"][3]["name"] = json!("");
    let legacy = decode_tree(&input).unwrap();
    assert_eq!(
        serde_json::to_value(current).unwrap(),
        serde_json::to_value(legacy).unwrap()
    );
}

#[test]
fn missing_module_port_parameter_literal_or_edge_names_are_rejected() {
    for node in [
        "/modulesp/0",
        "/modulesp/0/stmtsp/0",
        "/modulesp/0/stmtsp/0/valuep/0",
        "/modulesp/0/stmtsp/1",
        "/modulesp/0/stmtsp/4/itemsp/0/sentreep/0/sensesp/0/sensp/0",
    ] {
        let mut input = tree();
        let object = input.pointer_mut(node).unwrap().as_object_mut().unwrap();
        assert!(object.remove("name").is_some());
        assert!(decode_tree(&input).is_err(), "missing name at {node}");
        input.pointer_mut(node).unwrap()["name"] = json!("");
        assert!(decode_tree(&input).is_err(), "empty name at {node}");
    }
}
