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
        br#"{"files":{"x":{"filename":"ip.sv"}}}"#,
        &["ip.sv".into()],
        &request,
    )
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
