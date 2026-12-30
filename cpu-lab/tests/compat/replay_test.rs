use std::{env, path::PathBuf};
use syltest::{Design, Result};

#[test]
fn verify_python_receipts() -> Result<()> {
    let root = PathBuf::from(env::var_os("SYL_RECEIPTS").unwrap());
    let mul = Design::new("killable_mul_lo.syl", "KillableMulLo")
        .cwd(&root)
        .param("WIDTH", 32)
        .param("LATENCY", 1);
    for label in ["main", "multiclock"] {
        let report = mul
            .simulator()
            .replay(root.join(format!("{label}.jsonl")))?;
        assert_eq!(report.cycle, 6);
        assert!(report.failure.is_none());
    }
    assert!(
        mul.simulator()
            .replay(root.join("main.changed.jsonl"))
            .is_err()
    );
    let fifo = Design::new("fifo.syl", "AsyncFifo")
        .cwd(&root)
        .param("T_WIDTH", 8)
        .param("DEPTH", 4);
    let grouped = fifo.simulator().replay(root.join("fifo.jsonl"));
    if env::var("SYL_GROUPS").unwrap() == "1" {
        let report = grouped?;
        assert!(report.failure.is_none());
        assert_eq!(report.cycle, 15);
        assert!(
            fifo.simulator()
                .replay(root.join("fifo.changed.jsonl"))
                .is_err()
        );
    } else {
        assert!(grouped.is_err());
    }
    Ok(())
}
