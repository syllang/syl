use std::io::BufReader;
use syl_sim::vcd::{
    VcdReader,
    compare::{Alignment, Comparison, Error, Options, Signal, Unit},
};

fn compare(a: &str, b: &str, options: &Options<'_>) -> Result<Comparison, Error> {
    // Hosts can supply unrelated BufRead types. Split the second input across
    // arbitrary token boundaries without requiring a file or a seek.
    let left = VcdReader::new(a.as_bytes()).unwrap();
    let right = VcdReader::new(BufReader::with_capacity(3, b.as_bytes())).unwrap();
    left.compare(right, options)
}

fn wave(scale: &str, body: &str) -> String {
    format!(
        "$timescale {scale} $end $var wire 1 ! clk $end
         $var wire 4 = state [3:0] $end $var reg 4 = alias [3:0] $end
         $enddefinitions $end {body}"
    )
}

#[test]
fn exact_aliases_share_values_and_use_the_first_logical_path_in_context() {
    let a = wave("1ns", "#0 0! bx = #1 1! #4 0! bz = #8");
    let b = wave("1ps", "#0 0! bX = #1000 1! #2500 bZ = #4000 0! #8000");
    let result = compare(&a, &b, &Options::default()).unwrap();
    assert_eq!(result.coverage.unit, Unit::Femtosecond);
    assert_eq!(result.coverage.samples, 5);
    assert!(result.coverage.complete());
    assert_eq!(result.left_range, (0, 8));
    assert_eq!(result.right_range, (0, 8000));
    assert_eq!((result.left_tick, result.right_tick), (1, 2500));
    let diff = result.mismatch.as_ref().unwrap();
    assert_eq!(diff.path, "alias");
    assert_eq!(diff.sample.time, 2_500_000);
    assert_eq!(diff.sample.left.to_binary(), "xxxx");
    assert_eq!(diff.sample.right.to_binary(), "zzzz");
    assert_eq!(
        diff.context.iter().map(|s| s.time).collect::<Vec<_>>(),
        [0, 1_000_000, 2_500_000, 4_000_000, 8_000_000]
    );
    let values = result.signals().collect::<Vec<_>>();
    assert_eq!(
        values.iter().map(|x| x.0).collect::<Vec<_>>(),
        ["alias", "clk", "state"]
    );
    assert!(std::ptr::eq(values[0].1, values[2].1));
    assert!(std::ptr::eq(values[0].2, values[2].2));
}

#[test]
fn paired_names_and_independent_clocks_consume_only_the_selected_edge() {
    let a = wave(
        "1 ns",
        "#0 0! bx = #1 1! b1 = #2 0! b11 = #3 1! b10 = #4 0! b11 =",
    );
    let b = "$scope module TOP $end $var reg 4 ! q $end $var wire 1 = ck $end
        $upscope $end $enddefinitions $end
        #20 0= #21 1= bx ! #21 b1 ! #22 0= bz ! #25 1= b10 ! #26 0= b11 !";
    let mut options = Options {
        alignment: Alignment::Rising("clk", "TOP.ck"),
        signals: &[Signal {
            path: "Dut.state",
            left: "state",
            right: "TOP.q",
        }],
        ..Default::default()
    };
    let equal = compare(&a, b, &options).unwrap();
    assert!(equal.mismatch.is_none());
    assert_eq!(equal.coverage.unit, Unit::RisingEdge);
    assert_eq!(equal.coverage.samples, 2);
    assert_eq!(equal.left_tick, 3);
    assert_eq!(equal.right_tick, 25);
    let mut values = equal.signals();
    assert_eq!(values.len(), 1);
    assert_eq!(values.next().unwrap().2.to_binary(), "0010");

    options.alignment = Alignment::Falling("clk", "TOP.ck");
    let result = compare(&a, b, &options).unwrap();
    assert_eq!(result.coverage.unit, Unit::FallingEdge);
    let diff = result.mismatch.unwrap();
    assert_eq!(diff.path, "Dut.state");
    assert_eq!(diff.sample.time, 1);
    assert_eq!(diff.sample.right_tick, 22);
    assert_eq!(diff.context.len(), 2);
    assert_eq!(diff.sample.right.to_binary(), "zzzz");
    assert!(matches!(
        compare(&a, &b.replace("#25 1=", "#25 x="), &options),
        Err(Error::Right(_))
    ));
}

#[test]
fn early_difference_survives_truncation_but_equal_prefixes_fail() {
    let a = wave("1ns", "#0 0! b0 = #1 1! b1 = #2 0! #3 1!");
    let b = wave("1ps", "#0 0! b0 = #1000 1! b1 =");
    for alignment in [Alignment::Time, Alignment::Rising("clk", "clk")] {
        let options = Options {
            alignment,
            ..Default::default()
        };
        let Err(Error::Incomplete(coverage)) = compare(&a, &b, &options) else {
            panic!("equal prefix must fail")
        };
        assert!(!coverage.complete());
        let difference = compare(&a, &b.replace("b1 =", "bz ="), &options).unwrap();
        assert_eq!(difference.coverage, coverage);
        assert_eq!(difference.mismatch.unwrap().path, "alias");
        let malformed = format!("{a} #4 0! #5 b1q =");
        assert!(matches!(
            compare(&malformed, &b.replace("b1 =", "bz ="), &options),
            Err(Error::Left(_))
        ));
    }
}

#[test]
fn timestamps_retain_precision_past_u64_femtoseconds() {
    let end = 1_000_000_000_000_000_000_u64;
    let a = wave("100s", &format!("#0 0! b1 = #{end} b10 ="));
    let b = wave("10s", &format!("#0 0! b1 = #{} bz =", 10 * end));
    let result = compare(&a, &b, &Options::default()).unwrap();
    let time = u128::from(end) * 100_000_000_000_000_000;
    assert_eq!(result.coverage.left, time);
    assert_eq!(result.coverage.right, time);
    assert_eq!(result.mismatch.unwrap().sample.time, time);
    let options = Options {
        alignment: Alignment::Tick,
        ..Default::default()
    };
    let raw = compare(&a, &a.replace("100s", "1fs"), &options).unwrap();
    assert_eq!(raw.coverage.unit, Unit::Tick);
    assert_eq!(raw.coverage.left, u128::from(end));
}

#[test]
fn logical_output_and_reused_history_slots_are_budgeted_before_expansion() {
    let mut a = String::from("$var wire 4 ! q $end $enddefinitions $end");
    for i in 0..10_000 {
        a.push_str(&format!(" #{i} b{:b} !", i % 16));
    }
    let mut options = Options {
        context: 0,
        max_value_bytes: 40,
        ..Default::default()
    };
    assert_eq!(compare(&a, &a, &options).unwrap().coverage.samples, 10_000);
    let b = a.replacen("b0 !", "bz !", 1);
    assert!(matches!(
        compare(&a, &b, &options),
        Err(Error::ComparisonLimit(40))
    ));
    options.max_value_bytes = 56;
    assert_eq!(
        compare(&a, &b, &options)
            .unwrap()
            .mismatch
            .unwrap()
            .context
            .len(),
        1
    );
    options.max_value_bytes = 7;
    assert!(matches!(
        compare(&a, &a, &options),
        Err(Error::SignalLimit(7))
    ));
    options.max_value_bytes = 40;
    options.context = 1;
    assert!(matches!(
        compare(&a, &a, &options),
        Err(Error::ComparisonLimit(40))
    ));
}

#[test]
fn selected_names_do_not_expand_unrelated_buses_but_still_validate_them() {
    let mut a = "$var wire 1 ! flag $end ".to_owned();
    for i in 0..4096 {
        a.push_str(&format!("$var wire 1048576 s{i} bus{i} $end "));
    }
    a.push_str("$enddefinitions $end #0 0! ");
    for i in 0..4096 {
        a.push_str(&format!("bx s{i} "));
    }
    let b = "$var wire 1 ! done $end $enddefinitions $end #0 0!";
    let selected = Signal {
        path: "flag",
        left: "flag",
        right: "done",
    };
    let options = Options {
        signals: &[selected],
        max_value_bytes: 34,
        ..Default::default()
    };
    assert_eq!(compare(&a, b, &options).unwrap().signals().len(), 1);
    assert!(matches!(
        compare(&format!("{a} #1 b1j s11"), b, &options),
        Err(Error::Left(_))
    ));
    assert!(matches!(
        compare(&a, &a, &Options::default()),
        Err(Error::SignalLimit(_))
    ));
}

#[test]
fn incompatible_paths_clocks_scales_and_ranges_fail_before_equality() {
    let a = wave("1ns", "#0 0! b0 = #1 1!");
    let opts = Options::default();
    assert!(matches!(
        compare(&a, &a.replace("alias", "other"), &opts),
        Err(Error::Right(_))
    ));
    assert!(matches!(
        compare(&a, &a.replace("[3:0]", "[0:3]"), &opts),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        compare(&a, &a.replace("$timescale 1ns $end", ""), &opts),
        Err(Error::MissingTimescale)
    ));
    assert!(matches!(
        compare(&a, &a.replace("#0", "#1"), &opts),
        Err(Error::DifferentStarts)
    ));
    let signal = Signal {
        path: "a",
        left: "alias",
        right: "alias",
    };
    for options in [
        Options {
            context: 65,
            ..opts
        },
        Options {
            signals: &[signal, signal],
            ..opts
        },
        Options {
            alignment: Alignment::Rising("clk", "alias"),
            ..opts
        },
        Options {
            alignment: Alignment::Falling("missing", "clk"),
            ..opts
        },
        Options {
            alignment: Alignment::Falling("clk", "clk"),
            ..opts
        },
    ] {
        assert!(compare(&a, &a, &options).is_err());
    }
}

#[test]
fn two_instances_with_the_same_leaf_name_can_swap_codes_and_hierarchies() {
    let a = "$scope module first $end $var wire 1 ! valid $end $upscope $end
             $scope module second $end $var wire 1 = valid $end $upscope $end
             $enddefinitions $end #0 0! 1= #1 1! 0=";
    let b = "$scope module west $end $var wire 1 ! valid $end $upscope $end
             $scope module east $end $var wire 1 = valid $end $upscope $end
             $enddefinitions $end #0 1! 0= #1 0! 1=";
    let mut pairs = [
        Signal {
            path: "Top.b.valid",
            left: "second.valid",
            right: "west.valid",
        },
        Signal {
            path: "Top.a.valid",
            left: "first.valid",
            right: "east.valid",
        },
    ];
    let options = Options::new(Alignment::Time, &pairs);
    let result = compare(a, b, &options).unwrap();
    assert!(result.mismatch.is_none());
    assert_eq!(
        result
            .signals()
            .map(|(name, a, b)| (name, a.as_u64(), b.as_u64()))
            .collect::<Vec<_>>(),
        [
            ("Top.a.valid", Some(1), Some(1)),
            ("Top.b.valid", Some(0), Some(0)),
        ]
    );
    let bad = b.replace("#1 0! 1=", "#1 1! 1=");
    let diff = compare(a, &bad, &options).unwrap().mismatch.unwrap();
    assert_eq!(diff.path, "Top.b.valid");
    pairs[1].path = pairs[0].path;
    let err = compare(a, b, &Options::new(Alignment::Tick, &pairs)).unwrap_err();
    assert!(matches!(err, Error::Invalid(reason) if reason.contains("duplicate signal path")));
}

#[test]
fn dropping_header_names_preserves_alias_codes_and_validates_unselected_values() {
    let text = wave("1ns", "#0 0! bx = #1 1! b1 =");
    let mut left = VcdReader::new(text.as_bytes()).unwrap();
    let id = left.signals()["state"].id;
    left.retain_signals(|name, _| name == "alias");
    assert_eq!(left.signals().len(), 1);
    assert_eq!(left.signals()["alias"].id, id);
    let bad = format!("{text} #2 1!");
    let mut right = VcdReader::new(bad.as_bytes()).unwrap();
    right.retain_signals(|_, signal| signal.width == 4);
    right.retain_signals(|name, _| name == "alias");
    let err = left.compare(right, &Options::default()).unwrap_err();
    assert!(matches!(err, Error::Incomplete(_)));
    let malformed = format!("{text} #2 b1j !");
    let mut reader = VcdReader::new(malformed.as_bytes()).unwrap();
    reader.retain_signals(|name, _| name == "alias");
    assert!(reader.index(|_, _| true).is_err());
}
