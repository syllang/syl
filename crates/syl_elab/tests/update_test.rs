use syl_elab::HardwareCompiler;
use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

#[test]
fn update_binds_one_storage_and_shares_computed_bases() {
    let source = "bundle Row { tag: UInt<4>, valid: Bit, done: Bit }
        map commit(r: Row) -> Row = update(r, done: 1)
        map clear(r: Row) -> Row = update(commit(r), valid: 0)
        cell T(clk: in Clock, r: in Row, a: out Row, b: out Row) {
            reg q: Row
            next q := update(commit(r), valid: r.done)
            a := q
            b := clear(r)
        }";
    let file = SourceParser::new(source).parse_file().unwrap();
    let hir = SemanticSession::new(&[file]).resolve_hir().unwrap();
    let tir = hir.check_tir().unwrap();
    let output = HardwareCompiler::new().output_for_tir(&tir);
    assert!(
        output.diagnostics().is_empty(),
        "{:?}",
        output.diagnostics()
    );
    let dump = output.eir_build().unwrap().debug_dump();
    for (kind, count) in [
        ("storage ", 1),
        ("next ", 1),
        ("signal syl_update_", 2),
        ("drive syl_update_", 2),
    ] {
        assert_eq!(
            dump.lines()
                .filter(|l| l.trim_start().starts_with(kind))
                .count(),
            count,
            "{dump}"
        );
    }
}
