use super::*;

const DFF: &str = "
cell Top(clk:in Clock,d:in Bit)->q:Bit {
    reg state: Bit
    next state := d
    q := state
}";

#[test]
fn reference_receives_every_settled_phase_including_unchanged_inputs() {
    let p = TestProject::new();
    p.write("top.syl", DFF);
    p.write("flop.py", PEER);
    p.write(
        "s.json",
        &json!([
            {"drive":{"d":0}, "clocks":["clk"]},
            {"clocks":["clk"]},
            {},
            {"drive":{"d":"z"}, "clocks":["clk"]},
            {"drive":{"d":"x"}, "clocks":["clk"]}
        ])
        .to_string(),
    );
    let output = invoke(
        &p,
        &["--reference-model", "flop.py", "--stimulus", "s.json"],
    );
    success(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "reference samples=13\nTop cycles=4\nq=x\n"
    );
    let events = log(&p, "Top");
    assert_eq!(events[0]["role"], "reference");
    assert_eq!(
        events[1]["sample"],
        json!({"step":0,"cycle":0,"time":0,"phase":"drive"})
    );
    assert_eq!(events[1]["inputs"], json!({"clk":"0","d":"0"}));
    assert_eq!(
        events[2]["sample"],
        json!({"step":0,"cycle":1,"time":1,"phase":"rising"})
    );
    assert_eq!(
        events[3]["sample"],
        json!({"step":0,"cycle":1,"time":2,"phase":"falling"})
    );
    assert_eq!(
        events[4]["sample"],
        json!({"step":1,"cycle":1,"time":3,"phase":"drive"})
    );
    assert_eq!(
        events[7]["sample"],
        json!({"step":2,"cycle":2,"time":6,"phase":"drive"})
    );
    assert_eq!(events[7]["clock_changes"], json!({}));
    assert_eq!(events[14]["op"], "finish");
    fails(
        &p,
        &[
            "--reference-model",
            "flop.py",
            "--stimulus",
            "s.json",
            "--fail-on-x",
        ],
        "unknown output q=z",
    );
}

#[test]
fn reference_stops_at_first_four_state_mismatch_and_preserves_the_waveform() {
    let p = TestProject::new();
    p.write("top.syl", DFF);
    p.write("broken.py", PEER);
    p.write(
        "s.json",
        &json!([
            {"drive":{"d":1}, "clocks":["clk"]},
            {"drive":{"d":"x"}, "clocks":["clk"]},
            {"drive":{"d":1}, "clocks":["clk"]}
        ])
        .to_string(),
    );
    let output = invoke(
        &p,
        &[
            "--reference-model",
            "broken.py",
            "--stimulus",
            "s.json",
            "--vcd",
            "trace.vcd",
        ],
    );
    failure(&output);
    let json = report(&output);
    let diag = &json["diagnostics"][0];
    assert_eq!(diag["code"], "E_SIM");
    assert_eq!(
        diag["message"],
        "step 1, rising (cycle 2, sample 4): reference mismatch at Top.q: expected z, observed x"
    );
    let location = &diag["location"];
    assert_eq!(location["file"], "top.syl");
    let start = location["byte_start"].as_u64().unwrap() as usize;
    let end = location["byte_end"].as_u64().unwrap() as usize;
    assert!(DFF[start..end].contains('q'));
    let vcd = fs::read_to_string(p.0.join("trace.vcd")).unwrap();
    assert!(vcd.contains("#4\n"));
    assert!(!vcd.contains("#5\n"));
    assert_eq!(log(&p, "Top").len(), 6);
}

#[test]
fn reference_compares_inout_resolution_independently_of_the_extern_model() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "
        extern cell Pad(en:in Bit,pad:inout Bit)
        cell Top(en:in Bit,pad:inout Bit){let ip=place Pad(en:en,pad:pad)}",
    );
    for file in ["pad.py", "pad_reference.py", "bad_pad.py"] {
        p.write(file, PEER);
    }
    p.write(
        "s.json",
        &json!([
            {"drive":{"en":1}},
            {"drive":{"pad":0}},
            {"drive":{"en":0}},
            {"drive":{"pad":"z"}}
        ])
        .to_string(),
    );
    let args = |file| {
        [
            "--extern-model",
            "Top.ip=pad.py",
            "--reference-model",
            file,
            "--stimulus",
            "s.json",
        ]
    };
    success(&invoke(&p, &args("pad_reference.py")));
    let events = log(&p, "Top");
    assert_eq!(events[1]["inputs"]["pad"], "z");
    assert_eq!(events[2]["inputs"]["pad"], "0");
    assert_eq!(events[3]["inputs"]["pad"], "0");
    fails(&p, &args("bad_pad.py"), "expected z, observed 1");
}

#[test]
fn reference_rejects_vacuous_or_incomplete_checks_and_protects_its_file() {
    let p = TestProject::new();
    let path = p.write("flop.py", PEER);
    fs::hard_link(&path, p.0.join("alias")).unwrap();
    p.write("top.syl", "cell Top(d:in Bit) {}");
    fails(
        &p,
        &["--reference-model", "flop.py"],
        "at least one top output",
    );
    p.write("top.syl", DFF);
    fails(
        &p,
        &["--reference-model", "flop.py", "--vcd", "alias"],
        "refers to input",
    );
    fails(
        &p,
        &["--reference-model", "flop.py", "--seed", "10"],
        "conflicts",
    );
    assert!(!p.0.join("Top.jsonl").exists());
    assert_eq!(fs::read_to_string(path).unwrap(), PEER);
    p.write("missing.py", PEER);
    fails(
        &p,
        &["--reference-model", "missing.py"],
        "missing model output q",
    );
    p.write("s.json", "[]");
    for (flag, value) in [("--stimulus", "s.json"), ("--cycles", "0")] {
        let output = invoke(&p, &["--reference-model", "flop.py", flag, value]);
        success(&output);
        assert!(
            String::from_utf8(output.stdout)
                .unwrap()
                .contains("reference samples=1")
        );
    }
}

#[test]
fn overlays_feed_the_clocked_extern_and_all_images_remain_protected() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        r#"
        extern cell Tap(clk:in Clock,d:in UInt<8>,q:out UInt<8>)
        cell Top(clk:in Clock,addr:in UInt<2>)->q:UInt<8> {
            @mem_init_file("base.hex") mem words:[4] UInt<8>
            signal selected:UInt<8> := mem_read_comb(words,addr)
            let ip=place Tap(clk:clk,d:selected,q:q)
        }
    "#,
    );
    p.write("base.hex", "11 22 33 44\n");
    p.write("first.hex", "@1 66 55\n");
    p.write("last.hex", "@1 aa\n");
    p.write("flop.py", PEER);
    p.write("rom.py", PEER);
    p.write(
        "steps.json",
        &json!([
            {"drive":{"addr":0}, "clocks":["clk"], "expect":{"q":17}},
            {"drive":{"addr":1}, "clocks":["clk"], "expect":{"q":170}},
            {"drive":{"addr":2}, "clocks":["clk"], "expect":{"q":85}},
            {"drive":{"addr":3}, "clocks":["clk"], "expect":{"q":68}}
        ])
        .to_string(),
    );
    let args = [
        "--extern-model",
        "Top.ip=flop.py",
        "--reference-model",
        "rom.py",
        "--mem-init",
        "Top.words=first.hex",
        "--mem-init",
        "Top.words=last.hex",
        "--stimulus",
        "steps.json",
    ];
    for file in [
        "base.hex",
        "first.hex",
        "last.hex",
        "flop.py",
        "rom.py",
        "steps.json",
    ] {
        let alias = format!("{file}.vcd");
        fs::hard_link(p.0.join(file), p.0.join(&alias)).unwrap();
        fails(
            &p,
            &[&args[..], &["--vcd", &alias]].concat(),
            "refers to input",
        );
    }
    assert!(!p.0.join("Top.ip.jsonl").exists());
    assert!(!p.0.join("Top.jsonl").exists());
    let output = invoke(&p, &[&args[..], &["--vcd", "trace.vcd"]].concat());
    success(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "reference samples=12\nTop cycles=4\nq=01000100\n"
    );
    let calls = log(&p, "Top.ip");
    assert_eq!(calls[1]["inputs"]["d"], "00010001");
    assert_eq!(calls[4]["inputs"]["d"], "10101010");
    assert_eq!(calls[7]["inputs"]["d"], "01010101");
    assert_eq!(calls[10]["inputs"]["d"], "01000100");
}

#[test]
fn failed_reference_initialization_preserves_existing_waveform() {
    let p = TestProject::new();
    p.write("top.syl", DFF);
    p.write("bad_init.py", PEER);
    p.write("trace.vcd", "previous trace");
    fails(
        &p,
        &["--reference-model", "bad_init.py", "--vcd", "trace.vcd"],
        "model init #0",
    );
    assert_eq!(
        fs::read_to_string(p.0.join("trace.vcd")).unwrap(),
        "previous trace"
    );
}
