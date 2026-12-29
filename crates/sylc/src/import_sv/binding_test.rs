use super::*;
use crate::import_sv::{
    abi::{Direction, Port, Role},
    render,
};

#[test]
fn consumers_receive_verified_snapshots_even_after_input_changes() {
    let dir = tempfile::tempdir().unwrap();
    let abi = Abi {
        cell: "Bound".into(),
        module: "Vendor".into(),
        domain: None,
        parameters: vec![],
        ports: vec![Port {
            sv_name: "a".into(),
            syl_name: "a".into(),
            direction: Direction::Input,
            role: Role::Data,
            syl_type: "Bit".into(),
            signed: false,
            width: 1,
            packed: vec![],
            unpacked: None,
        }],
    };
    let source = "module Vendor(input a); endmodule";
    let declaration = render::declaration(&abi);
    let adapter = render::adapter(&abi);
    let manifest = Manifest {
        schema_version: 1,
        sources: vec![Artifact::output(&abi.module, "sv", source)],
        declaration: Artifact::output(&abi.cell, "syl", &declaration),
        adapter: Artifact::output(&abi.cell, "sv", &adapter),
        abi,
    };
    let path = dir.path().join("Bound.json");
    fs::write(&path, manifest.json().unwrap()).unwrap();
    fs::write(dir.path().join("Vendor.sv"), source).unwrap();
    fs::write(dir.path().join("Bound.syl"), &declaration).unwrap();
    fs::write(dir.path().join("Bound.sv"), &adapter).unwrap();

    let binding = read_binding(&path).unwrap();
    for name in ["Vendor.sv", "Bound.syl", "Bound.sv"] {
        fs::write(dir.path().join(name), "changed").unwrap();
    }
    assert_eq!(binding.source_text(0).unwrap(), source);
    assert_eq!(binding.source_text(1).unwrap(), adapter);
    assert!(binding.source_text(2).is_err());
    assert_eq!(binding.declaration_text(), declaration);
    assert!(read_binding(&path).is_err());
}
