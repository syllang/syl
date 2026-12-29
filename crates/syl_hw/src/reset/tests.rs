use super::{HwPortDomain, HwResetMode, HwResetPolarity};

#[test]
fn port_annotations_distinguish_anonymous_clocks_from_data() {
    let clock = HwPortDomain::Clock { name: None };
    let reset = HwPortDomain::Reset {
        name: Some("bus".into()),
        mode: HwResetMode::Async,
        polarity: HwResetPolarity::ActiveLow,
    };
    assert!(clock.is_clock());
    assert!(!clock.is_reset());
    assert_eq!(clock.name(), None);
    assert_eq!(clock.reset(), None);
    assert!(!reset.is_clock());
    assert!(reset.is_reset());
    assert_eq!(reset.name(), Some("bus"));
    assert_eq!(
        reset.reset(),
        Some((HwResetMode::Async, HwResetPolarity::ActiveLow))
    );
    assert!(!HwPortDomain::Data.is_clock());
    assert!(!HwPortDomain::Data.is_reset());
    assert_eq!(HwPortDomain::Data.name(), None);
    assert_eq!(HwPortDomain::Data.reset(), None);
}
