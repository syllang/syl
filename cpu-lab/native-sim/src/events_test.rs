use super::*;
use std::fs;

#[test]
fn detail_preserves_order_empty_chunks_and_final_partial_block() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path();
    let mut detail = Events::detail(path, 2 * BLOCK..2 * BLOCK + 1)?;
    let mut hot = Events::default();
    let start = [0_u64, 4, 0, 0];
    let bus = [2 * BLOCK, 1, 0x1000_0000, 1, 1, 65, 0, 0];
    let trap = [2 * BLOCK, 3, 4, 5, 6, 7, 8, 9, 10];
    for observer in [&mut detail, &mut hot] {
        observer.event(start, false)?;
        observer.event(bus, true)?;
        observer.event(trap, true)?;
    }
    let end = 2 * BLOCK + 1;
    assert_eq!(detail.finish(end)?, hot.finish(end)?);
    let le = |words: &[u64]| {
        words
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>()
    };
    let tail = [le(&bus), le(&trap)].concat();
    assert_eq!(fs::read(path.join("raw.bin"))?, tail);
    assert_eq!(fs::read(path.join("events.bin"))?, tail);
    assert_eq!(fs::read(path.join("traps.bin"))?, le(&trap));
    assert_eq!(
        fs::read_to_string(path.join("chunks.txt"))?,
        format!(
            "0 65536 {:x}\n65536 131072 {:x}\n131072 131073 {:x}\n",
            Sha256::digest(le(&start)),
            Sha256::digest([]),
            Sha256::digest(tail)
        )
    );
    Ok(())
}

#[test]
fn hot_and_detail_event_modes_match_checksums() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut detail = Events::detail(tmp.path(), 0..16)?;
    let mut hot = Events::default();
    let timer = [0_u64, 4, 0, 0];
    let bus = [5, 1, 0x8000_0000, 8, 0, 0, 0x1234_5678_9abc_def0, 0];
    let retire = [6, 2, 0x8000_0004, 3, 0x13, 1, 42];
    let trap = [7, 3, 0x8000_0008, 3, 7, 0x8000_0100, 0x1000_0004, 0, 0];
    detail.event_mode::<true, 4>(timer, false)?;
    hot.event_mode::<false, 4>(timer, false)?;
    detail.event_mode::<true, 8>(bus, false)?;
    hot.event_mode::<false, 8>(bus, false)?;
    detail.event_mode::<true, 7>(retire, true)?;
    hot.event_mode::<false, 7>(retire, true)?;
    detail.event_mode::<true, 9>(trap, true)?;
    hot.event_mode::<false, 9>(trap, true)?;
    assert_eq!(detail.finish(8)?, hot.finish(8)?);
    Ok(())
}
