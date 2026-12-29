use serde::{Deserialize, Serialize};
use syl_session::hardware::{Bindings, ParamValue};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Report {
    #[serde(with = "syl_session::instance::parameters")]
    effective: Bindings,
}

#[test]
fn external_reports_share_the_exact_instance_parameter_encoding() {
    let report = Report {
        effective: Bindings::from([
            ("FLAG".into(), ParamValue::Bool(true)),
            ("N".into(), ParamValue::Nat(u64::MAX)),
        ]),
    };
    let json = r#"{"effective":{"FLAG":true,"N":"18446744073709551615"}}"#;
    assert_eq!(serde_json::to_string(&report).unwrap(), json);
    assert_eq!(serde_json::from_str::<Report>(json).unwrap(), report);
    for bad in [
        r#"{"effective":{"N":1}}"#,
        r#"{"effective":{"N":"01"}}"#,
        r#"{"effective":{"N":"1","N":"2"}}"#,
        r#"{"effective":{"N":"18446744073709551616"}}"#,
        r#"{"effective":{"FLAG":"true"}}"#,
    ] {
        assert!(serde_json::from_str::<Report>(bad).is_err(), "{bad}");
    }
}
