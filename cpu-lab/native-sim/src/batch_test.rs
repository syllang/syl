use crate::plan::Plan;

#[test]
fn batch_env_parsing_and_auto_eligibility() {
    let full = Plan::parse("full", "", false).unwrap();
    let reqs = Plan::parse("requests", "", false).unwrap();
    let opted = Plan::parse("full", "lazy", false).unwrap();
    let prof = Plan::parse("full", "", true).unwrap();

    // Auto enables batch iff AOT cache is set, full phase, direct device, no profile, empty opt.
    let expected_aot = cfg!(all(
        feature = "aot",
        target_os = "linux",
        target_pointer_width = "64"
    ));
    assert_eq!(
        full.parse_batch("", "", "full", false, false, true).unwrap(),
        (expected_aot, 65536)
    );
    assert_eq!(
        full.parse_batch("", "7", "full", false, false, true)
            .unwrap(),
        (expected_aot, 7)
    );
    assert_eq!(
        full.parse_batch("off", "", "full", false, false, true)
            .unwrap(),
        (false, 65536)
    );
    assert_eq!(
        full.parse_batch("", "", "full", false, false, false)
            .unwrap(),
        (false, 65536)
    );
    assert_eq!(
        reqs.parse_batch("", "", "requests", false, false, true)
            .unwrap(),
        (false, 65536)
    );
    assert_eq!(
        full.parse_batch("", "", "full", true, false, true).unwrap(),
        (false, 65536)
    );
    assert_eq!(
        prof.parse_batch("", "", "full", false, true, true).unwrap(),
        (false, 65536)
    );
    assert_eq!(
        opted
            .parse_batch("", "", "full", false, false, true)
            .unwrap(),
        (false, 65536)
    );

    // Explicit v1 enforces all preconditions.
    if expected_aot {
        assert_eq!(
            full.parse_batch("v1", "1024", "full", false, false, true)
                .unwrap(),
            (true, 1024)
        );
    }
    assert!(full.parse_batch("v1", "", "full", false, false, false).is_err());
    assert!(reqs.parse_batch("v1", "", "requests", false, false, true).is_err());
    assert!(full.parse_batch("v1", "", "full", true, false, true).is_err());
    assert!(prof.parse_batch("v1", "", "full", false, true, true).is_err());
    assert!(opted.parse_batch("v1", "", "full", false, false, true).is_err());

    // Invalid mode or cap values are rejected cleanly.
    for bad_mode in ["v2", "on", "1", "true"] {
        assert!(full.parse_batch(bad_mode, "", "full", false, false, true).is_err());
    }
    for bad_cap in ["0", "65537", "-1", "abc"] {
        assert!(full.parse_batch("", bad_cap, "full", false, false, true).is_err());
    }
}
