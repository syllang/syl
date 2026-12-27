use super::{Command, Path, TestProject, failure, report, success};

fn check_and_emit(source: &str, expected: Option<(&str, &str)>) {
    let project = TestProject::new();
    project.write("top.syl", source);
    let std = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/std");
    let rtl = project.0.join("top.sv");
    let mut prior = None;
    for mode in ["check", "emit"] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sylc"));
        command
            .current_dir(&project.0)
            .args([
                mode,
                "top.syl",
                "--diagnostics-format",
                "json",
                "--std-root",
            ])
            .arg(&std);
        if mode == "emit" {
            command.args(["--top", "Top", "--out", "top.sv"]);
        }
        let output = command.output().unwrap();
        let Some((message, call)) = expected else {
            success(&output);
            assert_eq!(rtl.exists(), mode == "emit");
            continue;
        };
        failure(&output);
        assert!(!rtl.exists());
        let document = report(&output);
        if let Some(previous) = prior.replace(document.clone()) {
            assert_eq!(document, previous);
        }
        let diagnostics = document["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), 1, "{document}");
        let error = &diagnostics[0];
        assert_eq!(error["code"], "E_MIDDLE_COMPILE_ERROR");
        assert!(
            error["message"].as_str().unwrap().contains(message),
            "{error}"
        );
        assert!(
            error["location"]["file"]
                .as_str()
                .unwrap()
                .ends_with("fifo.syl")
        );
        let site = &error["related"][0]["location"];
        assert_eq!(site["file"], "top.syl");
        let start = source.find(call).unwrap();
        assert_eq!(site["byte_start"], start);
        assert_eq!(site["byte_end"], start + call.len());
    }
}

#[test]
fn async_fifo_checks_its_inplace_guard_at_the_concrete_call() {
    let source = r#"use std.fifo.AsyncFifo
cell Top<W:Domain, R:Domain>(
    wclk:in Clock<W>, wrst:in Reset<W>, push:in Bit, wdata:in UInt<16>,
    rclk:in Clock<R>, rrst:in Reset<R>, pop:in Bit,
    full:out Bit, empty:out Bit, rdata:out UInt<16>,
) {
    place AsyncFifo<UInt<16>,6,3,W,R>(
        wclk:wclk, wrst:wrst, push:push, wdata:wdata,
        rclk:rclk, rrst:rrst, pop:pop, full:full, empty:empty, rdata:rdata,
    )
}"#;
    check_and_emit(
        source,
        Some(("AsyncFifo requires DEPTH", "AsyncFifo<UInt<16>,6,3,W,R>")),
    );
    check_and_emit(&source.replace(",6,3,", ",8,3,"), None);
}

#[test]
fn stream_fifo_keeps_address_and_count_guards_across_placed_wrappers() {
    let source = r#"use std.stream.Stream
use std.fifo.StreamSyncFifo
cell Top<D:Domain>(clk:in Clock<D>, rst:in Reset<D>, up:in Stream<UInt<8>>.sink)
    -> down:Stream<UInt<8>>.source {
    let q = place StreamSyncFifo<UInt<8>,6,2,3,D>(clk:clk, rst:rst, up:up)
    down.payload := q.payload
    down.valid := q.valid
    q.ready := down.ready
}"#;
    check_and_emit(
        source,
        Some((
            "SyncFifo ADDR_W too small",
            "StreamSyncFifo<UInt<8>,6,2,3,D>",
        )),
    );
    check_and_emit(
        &source.replace(",6,2,3,", ",8,3,3,"),
        Some((
            "SyncFifo CNT_W too small",
            "StreamSyncFifo<UInt<8>,8,3,3,D>",
        )),
    );
    check_and_emit(&source.replace(",6,2,3,", ",6,3,3,"), None);
}

#[test]
fn symbolic_loop_mutation_reports_its_range_before_backend_lowering() {
    let source = r#"cell Top<N:nat>() {
        var total:nat=0
        for i in 0..N { total=total+1 }
        if total == 3 { compile_error("three") }
    }"#;
    let project = TestProject::new();
    project.write("top.syl", source);
    for mode in ["check", "emit"] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sylc"));
        command.current_dir(&project.0).args([
            mode,
            "top.syl",
            "--no-std",
            "--diagnostics-format",
            "json",
        ]);
        if mode == "emit" {
            command.args(["--top", "Top", "--out", "top.sv"]);
        }
        let output = command.output().unwrap();
        failure(&output);
        assert!(!project.0.join("top.sv").exists());
        let document = report(&output);
        let errors = document["diagnostics"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{document}");
        assert_eq!(errors[0]["code"], "E_MIDDLE_SYMBOLIC_LOOP_MUTATION");
        assert!(errors[0]["message"].as_str().unwrap().contains("total"));
        assert_eq!(
            errors[0]["location"]["byte_start"],
            source.find("0..N").unwrap()
        );
    }
    check_and_emit(&source.replace("0..N", "0..2"), None);
    check_and_emit(
        &source.replace("total=total+1", "var total:nat=i total=total+1"),
        None,
    );
    check_and_emit(
        &source.replace("total=total+1", "if true {var total:nat=i total=total+1}"),
        None,
    );
    check_and_emit(&source.replace("total=total+1", "total=total"), None);
    check_and_emit(
        &source.replace("total=total+1", "var local:nat=i local=local+1"),
        None,
    );
}
