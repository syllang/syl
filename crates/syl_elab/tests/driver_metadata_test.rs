mod support;

use support::MiddleCompiler;
use syl_elab::ElaborationOutput;
use syl_hw::{HwGuardFrame, HwItem, HwPlace, ParametricHwItem};
use syl_syntax::SourceParser;

struct DriverMetadataHarness {
    middle: MiddleCompiler,
}

impl DriverMetadataHarness {
    fn new() -> Self {
        Self {
            middle: MiddleCompiler::new(),
        }
    }

    fn compile_output(&self, sources: &[&str]) -> Result<ElaborationOutput, String> {
        let mut files = Vec::new();
        for source in sources {
            let file = SourceParser::new(source).parse_file().map_err(|errs| {
                errs.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            })?;
            files.push(file);
        }
        self.middle
            .output_files(&files)
            .map_err(|err| err.to_string())
    }
}

#[test]
fn inline_cell_driver_facts_keep_expansion_origin() {
    let output = DriverMetadataHarness::new()
        .compile_output(&[r#"
cell MakeBit() -> y: Bit {
    y := 1
}

cell Top(y: out Bit) {
    let made = inplace MakeBit()
    y := made
}
"#])
        .expect("inplace cell expansion must still compile");
    let metadata = output
        .metadata()
        .expect("successful elaboration must expose hardware metadata");

    let fact = metadata
        .driver_facts()
        .iter()
        .find(|fact| {
            fact.module() == "Top"
                && (matches!(fact.target_place(), HwPlace::Ident(name) if name == "made")
                    || matches!(fact.target_place(), HwPlace::Object { name, .. } if name == "made"))
        })
        .expect("inlined cell result drive must be present as a driver fact");
    let expansion = fact
        .origin()
        .expansion_stack()
        .last()
        .expect("inlined cell drive must retain expansion stack");

    assert_eq!(expansion.callable(), "MakeBit");
    assert_eq!(expansion.instance(), "made");
}

#[test]
fn hwir_items_keep_expansion_origin() {
    let output = DriverMetadataHarness::new()
        .compile_output(&[r#"
cell MakeBit() -> y: Bit {
    signal tmp: Bit := 1
    y := tmp
}

cell Top(y: out Bit) {
    let made = inplace MakeBit()
    y := made
}
"#])
        .expect("inline cell expansion must still compile");
    let hwir = output
        .hwir()
        .expect("successful elaboration must produce HW IR");
    let module = hwir
        .modules()
        .iter()
        .find(|module| module.name() == "Top")
        .expect("Top module should be present");
    let origin = module
        .items()
        .iter()
        .find_map(|item| match item {
            ParametricHwItem::Core {
                item: HwItem::SignalDecl { name, .. },
                origin,
            } if name == "made_tmp" => Some(origin),
            _ => None,
        })
        .expect("inlined cell signal item should be present");
    let expansion = origin
        .expansion_stack()
        .last()
        .expect("inlined cell item must retain expansion stack");

    assert_eq!(expansion.callable(), "MakeBit");
    assert_eq!(expansion.instance(), "made");
}

#[test]
fn exposes_driver_metadata_on_hwir() {
    let output = DriverMetadataHarness::new()
        .compile_output(&[r#"
cell Top(y: out Bit) {
    signal tmp: Bit := 1
    y := tmp
}
"#])
        .expect("middle pipeline must produce HWIR with sidecar driver metadata");
    let metadata = output
        .metadata()
        .expect("successful elaboration must expose hardware metadata");

    assert!(
        metadata
            .driver_facts()
            .iter()
            .any(|fact| fact.module() == "Top" && fact.target() == "y" && fact.guard() == "root")
    );
    assert!(metadata.driver_facts().iter().any(|fact| {
        fact.module() == "Top"
            && (matches!(fact.target_place(), HwPlace::Ident(name) if name == "y")
                || matches!(fact.target_place(), HwPlace::Object { name, .. } if name == "y"))
    }));
    assert!(
        metadata
            .read_facts()
            .iter()
            .any(|fact| fact.module() == "Top" && fact.source() == "tmp" && fact.guard() == "root")
    );
    assert!(metadata.read_facts().iter().any(|fact| {
        fact.module() == "Top"
            && (matches!(fact.source_place(), HwPlace::Ident(name) if name == "tmp")
                || matches!(fact.source_place(), HwPlace::Object { name, .. } if name == "tmp"))
    }));
    assert!(
        metadata
            .create_facts()
            .iter()
            .any(|fact| fact.module() == "Top" && fact.name() == "tmp")
    );
}

#[test]
fn exposes_structured_driver_guards_on_hwir() {
    let output = DriverMetadataHarness::new()
        .compile_output(&[r#"
cell Top<ENABLE: bool>(y: out Bit) {
    if ENABLE {
        y := 0
    } else {
        y := 1
    }
}
"#])
        .expect("if/else guarded drivers must be represented as mutually exclusive facts");
    let metadata = output
        .metadata()
        .expect("successful elaboration must expose hardware metadata");

    let guarded_y: Vec<_> = metadata
        .driver_facts()
        .iter()
        .filter(|fact| fact.module() == "Top" && fact.target() == "y")
        .collect();

    assert_eq!(guarded_y.len(), 2);
    let then_label = guarded_y
        .iter()
        .find_map(|fact| match fact.guard_model().frames() {
            [HwGuardFrame::IfThen { label }] => Some(label),
            _ => None,
        });
    let else_label = guarded_y
        .iter()
        .find_map(|fact| match fact.guard_model().frames() {
            [HwGuardFrame::IfElse { label }] => Some(label),
            _ => None,
        });

    assert!(then_label.is_some());
    assert_eq!(then_label, else_label);
}

#[test]
fn cdc_contracts_are_looked_up_by_canonical_module_path() {
    let output = DriverMetadataHarness::new()
        .compile_output(&[r#"
@cdc_sync(async_in, y, clk)
cell Bridge(clk: in Clock, async_in: in Bit) -> y: Bit {
    reg a: Bit
    reg b: Bit
    next a := async_in
    next b := a
    y := b
}
cell Other(x: in Bit) -> y: Bit { y := x }
"#])
        .unwrap();
    let meta = output.metadata().unwrap();
    let modules = output.hwir().unwrap().modules();
    let path = |name| {
        modules
            .iter()
            .find(|m| m.name() == name)
            .unwrap()
            .canonical_path()
    };
    let crossings = meta.cdc_crossings(path("Bridge"));
    assert_eq!(crossings.len(), 1);
    assert_eq!(crossings[0].input_port(), "async_in");
    assert_eq!(crossings[0].output_port(), "y");
    assert_eq!(crossings[0].dst_clock(), "clk");
    assert!(meta.cdc_crossings(path("Other")).is_empty());
    assert!(
        meta.cdc_crossings(&["absent".into(), "Bridge".into()])
            .is_empty()
    );
}

#[test]
fn nested_inline_arguments_keep_static_and_runtime_index_roles() {
    let source = r#"
cell Item(clk:in Clock, i:in Bit) -> y:Bit {
    reg q:Bit
    next q := i
    y := q
}
cell Wrap(clk:in Clock, i:in Bit) -> y:Bit {
    let nested = inplace Item(clk, i)
    y := nested
}
cell Top<N:nat=2,>(clk:in Clock, data:in [N] Bit,
    bits:in [2]Bit, k:in UInt<1>, addr:in UInt<2>, w:in Bit) -> y:Bit {
    mem ram:[4]Bit
    mem_write(ram,clk,1,addr,w)
    let lanes = for j in 0..N { inplace Wrap(clk, data[j]) }
    let chosen = inplace Wrap(clk, bits[k])
    let stored = inplace Wrap(clk, ram[addr])
    y := chosen xor stored
}"#;
    let output = DriverMetadataHarness::new()
        .compile_output(&[source])
        .unwrap();
    let metadata = output
        .metadata()
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics()));
    let reads = metadata
        .read_facts()
        .iter()
        .filter(|r| r.module() == "Top" && r.origin().expansion_stack().len() == 2)
        .map(|r| r.source())
        .collect::<Vec<_>>();
    for expected in ["idx(data,j_0)", "idx(bits,k)", "k", "ram", "addr"] {
        assert!(reads.contains(&expected), "{expected} in {reads:?}");
    }
    assert!(!reads.contains(&"j_0"));
    assert!(!reads.contains(&"idx(ram,addr)"));
}

#[test]
fn placed_and_inlined_memory_arguments_keep_word_bits_and_runtime_indices() {
    let design = r#"
cell Sample(clk:in Clock, i:in Bit) -> y:Bit { reg q:Bit next q:=i y:=q }
cell Top(clk:in Clock, i:in UInt<4>, addr:in UInt<3>, sel:in UInt<2>) -> y:Bit {
    mem ram:[8]UInt<4>
    mem_write(ram,clk,1,addr,i)
    let nested = place Sample(clk, ram[addr][sel])
    y := nested
}"#;
    for mode in ["place", "inplace"] {
        let source = design.replace("= place", &format!("= {mode}"));
        let output = DriverMetadataHarness::new()
            .compile_output(&[&source])
            .unwrap();
        let metadata = output
            .metadata()
            .unwrap_or_else(|| panic!("{:?}", output.diagnostics()));
        let reads = metadata
            .read_facts()
            .iter()
            .filter(|r| r.module() == "Top")
            .map(|r| r.source())
            .collect::<Vec<_>>();
        for expected in ["idx(ram,sel)", "sel", "addr"] {
            assert!(reads.contains(&expected), "{mode} {expected} in {reads:?}");
        }
        assert!(!reads.iter().any(|read| read.contains("idx(ram,addr)")));
    }
}
