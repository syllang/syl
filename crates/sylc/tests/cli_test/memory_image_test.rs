use super::{TestProject, failure, success};

#[test]
fn firmware_attribute_and_cli_overlay_are_applied_before_startup() {
    let t = TestProject::new();
    t.write(
        "Rom.syl",
        r#"cell Rom(clk:in Clock)->q:UInt<8>{
        @mem_init_file("fw.hex") mem words:[4] UInt<8>
        q:=mem_read_comb(words,2)
    }"#,
    );
    t.write("fw.hex", "ff 00\n@2 55 // known startup\n");
    let rtl = t.run("", &["emit", "Rom.syl"]);
    success(&rtl);
    assert!(String::from_utf8_lossy(&rtl.stdout).contains("initial $readmemh(\"fw.hex\", words);"));
    let args = ["sim", "Rom.syl", "--top", "Rom", "--cycles", "1"];
    let run = t.run("", &args);
    success(&run);
    assert!(String::from_utf8_lossy(&run.stdout).contains("q=01010101"));
    t.write("patch.hex", "@02 aA");
    let overlay = |arg| t.run("", &[&args[..], &["--mem-init", arg]].concat());
    let run = overlay("Rom.words=patch.hex");
    success(&run);
    assert!(String::from_utf8_lossy(&run.stdout).contains("q=10101010"));
    for spec in ["patch.hex", "words=missing.hex", "missing=patch.hex"] {
        failure(&overlay(spec));
    }
    for image in ["@4 aa", "@0 100", "/* missing", "@gg", "gg"] {
        t.write("patch.hex", image);
        failure(&overlay("words=patch.hex"));
    }
}
