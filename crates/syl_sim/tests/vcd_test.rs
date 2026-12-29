use std::io::BufReader;
use syl_sim::{Value, vcd::VcdReader};

const HEADER: &str = r#"
$date
  A date
$end
$version test $end
$timescale 10 ps $end
$scope module Top $end
  $var wire 1 ! clk $end
  $var reg 4 % bus [3:0] $end
  $var wire 1 $end unusual $end
  $scope module lanes[3] $end
    $var wire 4 % alias [ 0 : 3 ] $end
    $var wire 4 # uninitialized[3:0] $end
    $var wire 1 + a [3] $end
    $var wire 1 $ a [4] $end
  $upscope $end
$upscope $end
$enddefinitions $end
"#;

#[test]
fn declarations_and_changes_survive_arbitrary_buffer_boundaries() {
    let input = format!(
        "{HEADER}{}",
        r#"
$dumpvars 0! b1 % Z$end 0+ 1$ $end
#3 1! #3 0! $comment ignore #100 $end
#4 bx1 %
#5 bz0X %
#6 bZZ0x %
#9 1!
#10
"#
    );
    for capacity in [1, 2, 3, 7, 1024] {
        let reader = VcdReader::new(BufReader::with_capacity(capacity, input.as_bytes())).unwrap();
        assert_eq!(reader.timescale_fs(), Some(10_000));
        let table = reader.signals();
        assert_eq!(table["Top.bus"].id, table["Top.lanes[3].alias"].id);
        assert_eq!(table["Top.bus"].range, Some((3, 0)));
        assert_eq!(table["Top.lanes[3].alias"].range, Some((0, 3)));
        assert_eq!(table["Top.lanes[3].uninitialized"].range, Some((3, 0)));
        assert_eq!(table["Top.unusual"].code, "$end");
        let index = reader.index(|_, _| true).unwrap();
        assert_eq!(index.range(), Some((0, 10)));
        let bus = index.changes("Top.bus").unwrap();
        assert_eq!(bus.len(), 3);
        assert_eq!(bus[0], (0, Value::from_u64(4, 1)));
        assert_eq!(bus[1], (4, "xxx1".parse().unwrap()));
        assert_eq!(bus[2], (5, "zz0x".parse().unwrap()));
        assert!(std::ptr::eq(
            index.changes("Top.lanes[3].alias").unwrap(),
            bus
        ));
        assert_eq!(index.value_at("Top.bus", 10), Some(&bus[2].1));
        assert!(index.value_at("Top.bus", 11).is_none());
        assert_eq!(index.value_at("Top.unusual", 0), Some(&Value::z(1)));
        assert_eq!(
            index.value_at("Top.lanes[3].a[4]", 2),
            Some(&Value::from_u64(1, 1))
        );
        assert_eq!(index.value_at("Top.clk", 8), Some(&Value::zero(1)));
        assert_eq!(index.changes("Top.clk").unwrap().len(), 2);
        assert_eq!(
            index.changes("Top.lanes[3].uninitialized"),
            Some([].as_slice())
        );
        assert!(index.changes("Top.lanes[3].missing").is_none());
    }
}

#[test]
fn streaming_selects_an_alias_and_tracks_gaps_in_recording() {
    let input = format!("{HEADER}#2 b1 % 1! #3 $dumpoff $end #4 #5 $dumpon b0 % $end #8");
    let reader = VcdReader::new(input.as_bytes()).unwrap();
    let id = reader.signals()["Top.bus"].id;
    let mut stream = reader.select(|p, _| p == "Top.lanes[3].alias");
    for (time, bits) in [(2, "0001"), (3, "xxxx"), (4, ""), (5, "0000"), (8, "")] {
        let tick = stream.next_tick().unwrap().unwrap();
        assert_eq!(tick.time, time);
        if bits.is_empty() {
            assert!(tick.updates.is_empty());
        } else {
            assert_eq!(tick.updates.len(), 1);
            assert_eq!(tick.updates[&id].to_binary(), bits);
        }
    }
    assert!(stream.next_tick().unwrap().is_none());
    assert!(stream.next_tick().unwrap().is_none());
}

#[test]
fn selection_keeps_only_requested_names_and_sparse_four_state_values() {
    let input = format!("{HEADER}#10 #20 bzx % 1$ #25 b100 % #40");
    let reader = VcdReader::new(input.as_bytes()).unwrap();
    let index = reader.index(|path, _| path == "Top.bus").unwrap();
    assert_eq!(index.signals().len(), 1);
    assert_eq!(index.timescale_fs(), Some(10_000));
    assert_eq!(index.range(), Some((10, 40)));
    assert_eq!(index.value_at("Top.bus", 19), None);
    assert_eq!(
        index.value_at("Top.bus", 24),
        Some(&"zzzx".parse().unwrap())
    );
    assert_eq!(
        index.value_at("Top.bus", 25),
        Some(&"0100".parse().unwrap())
    );
    assert_eq!(index.value_at("Top.lanes[3].alias", 25), None);
}

#[test]
fn literal_dots_cannot_alias_an_instance_path() {
    let input = r#"
$var wire 1 ! a.b $end
$scope module a $end
$var wire 1 % b $end
$upscope $end
$enddefinitions $end
#18446744073709551615 0! 1%
"#;
    let index = VcdReader::new(input.as_bytes())
        .unwrap()
        .index(|_, _| true)
        .unwrap();
    assert_eq!(index.timescale_fs(), None);
    assert_eq!(index.value_at(r"a\.b", u64::MAX), Some(&Value::zero(1)));
    assert_eq!(
        index.value_at("a.b", u64::MAX),
        Some(&Value::from_u64(1, 1))
    );
}

#[test]
fn malformed_headers_and_unselected_events_are_diagnostics() {
    for bad in [
        "$upscope $end",
        "$scope module unterminated $end",
        "$scope module bad missing-end",
        "$timescale 2ns $end",
        "$timescale 10ps $end $timescale 1ns $end",
        "$timescale 1zs $end",
        "$var wire 4 ! a [3:1] $end",
        "$var wire 4 ! a[4:0] $end",
        "$var wire 4 ! a [bad] $end",
        "$var wire 1 ! a $end $var wire 2 ! b $end",
        "$var wire 1 ! a $end $var wire 1 # a $end",
        "$var real 64 ! a $end",
        "$var wire 0 ! a $end",
        "$var wire 4294967295 ! a $end",
        "$var wire 1 ! $end",
        "$var wire 1 ! bad [",
        "$unknown $end",
        "$comment missing",
    ] {
        let input = format!("{bad}\n$enddefinitions $end\n");
        let error = VcdReader::new(input.as_bytes())
            .err()
            .unwrap_or_else(|| panic!("{bad}"));
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("VCD line"));
    }
    for bad in [
        "#2 #1",
        "#-1",
        "#+2",
        "#18446744073709551616",
        "b10q %",
        "B %",
        "b0b1 %",
        "b00000 %",
        "b10 !",
        "b0",
        "x%",
        "1?",
        "0",
        "#1 $comment missing",
        "$dumpvars 1!",
        "$dumpall #2 $end",
        "$dumpvars $dumpon $end $end",
        "$end",
        "$dumpoff $end 1!",
        "$scope module nope $end",
        "r3.14 %",
    ] {
        let input = format!("{HEADER}#0 1!\n{bad}");
        let mut stream = VcdReader::new(input.as_bytes())
            .unwrap()
            .select(|_, _| false);
        let error = loop {
            match stream.next_tick() {
                Err(err) => break err,
                Ok(None) => panic!("accepted {bad}"),
                Ok(Some(tick)) => assert!(tick.updates.is_empty()),
            }
        };
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(stream.next_tick().unwrap().is_none());
    }
}

#[test]
fn wide_unselected_signals_do_not_expand_into_updates() {
    let mut input = String::from("$var wire 1 ! clk $end\n");
    for i in 0..4096 {
        input.push_str(&format!("$var wire 1048576 a{i} net{i} $end\n"));
    }
    input.push_str("$enddefinitions $end\n#1 1!\n");
    for i in 0..4096 {
        input.push_str(&format!("bx a{i}\n"));
    }
    let index = VcdReader::new(input.as_bytes())
        .unwrap()
        .index(|p, _| p == "clk")
        .unwrap();
    assert_eq!(index.signals().len(), 1);
    assert_eq!(index.value_at("clk", 1), Some(&Value::from_u64(1, 1)));
}

#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

#[test]
fn native_writer_round_trips_full_width_values_at_settled_ticks() {
    use syl_sim::{SimDesign, Simulator, VcdWriter};
    let output = fixture::compile(&[(
        "wave",
        "cell Forward(a: in UInt<131>) -> y: UInt<131> { y := a }",
    )]);
    let design = SimDesign::lower(&output, "Forward", &Default::default()).unwrap();
    let mut sim = Simulator::new(&design);
    let mut writer = VcdWriter::new(Vec::new(), &design).unwrap();
    let mixed: Value = format!("10z{}x", "0".repeat(127)).parse().unwrap();
    for (time, value) in [
        (0, Value::x(131)),
        (1, Value::zero(131)),
        (1, mixed.clone()),
        (8, Value::z(131)),
    ] {
        sim.drive_named("a", value).unwrap();
        sim.eval_comb().unwrap();
        writer.sample(time, &sim).unwrap();
    }
    let bytes = writer.finish().unwrap();
    let index = VcdReader::new(bytes.as_slice())
        .unwrap()
        .index(|_, _| true)
        .unwrap();
    assert_eq!(index.timescale_fs(), Some(1_000_000));
    for path in ["Forward.a", "Forward.y"] {
        assert_eq!(index.changes(path).unwrap().len(), 3);
        assert_eq!(index.value_at(path, 0), Some(&Value::x(131)));
        assert_eq!(index.value_at(path, 6), Some(&mixed));
        assert_eq!(index.value_at(path, 8), Some(&Value::z(131)));
    }
}

#[test]
fn dump_gaps_preserve_parameters_recorded_only_in_the_initial_dumpall() {
    let input = r#"
$scope module Top $end
$scope begin lanes[2] $end
$var wire 8 ! data [7:0] $end
$var parameter 3 * k $end
$upscope $end
$upscope $end
$enddefinitions $end
$dumpall b10 * $end
#0 $dumpvars b1 ! $end
#7000 $dumpoff bx ! $end
#12000 $dumpon b0 ! $end
"#;
    let index = VcdReader::new(input.as_bytes())
        .unwrap()
        .index(|_, _| true)
        .unwrap();
    assert_eq!(
        index.changes("Top.lanes[2].k").unwrap(),
        &[(0, Value::from_u64(3, 2))]
    );
    assert_eq!(
        index.value_at("Top.lanes[2].data", 9000),
        Some(&Value::x(8))
    );
    assert_eq!(
        index.value_at("Top.lanes[2].data", 12000),
        Some(&Value::zero(8))
    );
}

#[test]
fn header_comments_preserve_versioned_source_digests_and_reject_injection() {
    use syl_sim::vcd::write_source_digest;
    let mut bytes = b"$comment $end\n".to_vec();
    let digest = "ab01".repeat(16);
    write_source_digest(&mut bytes, 1, &digest).unwrap();
    bytes.extend_from_slice(HEADER.as_bytes());
    let reader = VcdReader::new(bytes.as_slice()).unwrap();
    assert_eq!(reader.source_digest(), Some((1, digest.as_str())));
    assert_eq!(
        VcdReader::new(HEADER.as_bytes()).unwrap().source_digest(),
        None
    );
    for bad in ["", "short", "injected $end $scope module fake $end"] {
        let mut bytes = Vec::new();
        assert!(write_source_digest(&mut bytes, 1, bad).is_err());
        assert!(bytes.is_empty());
    }
    let comment = format!("$comment syl.trace.source 2 {digest} $end");
    for prefix in [
        format!("{comment}\n{comment}"),
        format!("$comment syl.trace.source 0 {digest} $end"),
        "$comment syl.trace.source 1 bad $end".to_string(),
    ] {
        let input = format!("{prefix}\n{HEADER}");
        assert!(VcdReader::new(input.as_bytes()).is_err());
    }
}
