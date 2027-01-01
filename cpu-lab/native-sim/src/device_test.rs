use super::*;

fn board(bytewise: bool) -> Board {
    Board {
        ram: vec![0; SIZE],
        bytewise,
        compare: u64::MAX,
        shutdown: None,
        uart: vec![],
    }
}

fn write(addr: u64, bytes: usize) -> Access {
    Access {
        addr,
        bytes,
        store: true,
        data: 0x8877_6655_4433_2211,
    }
}

#[test]
fn ram_last_word_all_sizes_and_errors() {
    for bytewise in [true, false] {
        let mut board = board(bytewise);
        for bytes in [1, 2, 4, 8] {
            let end = BASE + SIZE as u64;
            let a = write(end - bytes as u64, bytes);
            let b = write(end, bytes);
            assert_eq!(board.respond(a, 0), (0, false));
            assert_eq!(board.respond(b, 0), (0, true));
            assert_eq!(board.respond(write(u64::MAX, bytes), 0), (0, true));
            assert_eq!(board.respond(write(BASE - 8, bytes), 0), (0, true));
            if bytes != 1 {
                assert_eq!(board.respond(write(a.addr - 1, bytes), 0), (0, true));
            }
            board.commit(a);
            assert_eq!(
                board.respond(
                    Access {
                        store: false,
                        data: 0,
                        ..a
                    },
                    0
                ),
                (a.data & (u64::MAX >> (64 - bytes * 8)), false)
            );
            assert_eq!(board.ram[SIZE - bytes - 1], 0);
        }
    }
}

#[test]
fn side_effects_only_on_commit() {
    let mut b = board(false);
    let cmp = write(MTIMECMP, 8);
    assert_eq!(b.respond(cmp, 1), (u64::MAX, false));
    b.commit(cmp);
    assert_eq!(b.respond(cmp, 2), (cmp.data, false));
    assert_eq!(b.respond(write(MTIME, 8), 3), (0, true));
    assert_eq!(
        b.respond(
            Access {
                store: false,
                ..write(MTIME, 8)
            },
            3
        ),
        (3, false)
    );
    assert_eq!(
        b.respond(
            Access {
                store: false,
                ..write(STATUS, 1)
            },
            3
        ),
        (0x60, false)
    );
    assert_eq!(b.respond(write(TX, 2), 3), (0, true));
    for _ in 0..2 {
        assert_eq!(b.respond(write(TX, 1), 3), (0, false));
    }
    assert!(b.uart.is_empty());
    b.commit(write(TX, 1));
    b.commit(write(TX, 1));
    assert_eq!(b.uart, [0x11, 0x11]);
    assert_eq!(b.respond(write(SHUTDOWN, 8), 3), (0, true));
    assert_eq!(b.shutdown, None);
    b.commit(write(SHUTDOWN, 4));
    assert_eq!(b.shutdown, Some(0x4433_2211));
}

#[test]
fn direct_and_bytewise_ram_match_across_offsets_and_sizes() {
    let mut direct = board(false);
    let mut bytewise = board(true);
    let patterns = [
        (BASE, 1, 0xab),
        (BASE + 2, 2, 0xcdef),
        (BASE + 4, 4, 0x0123_4567),
        (BASE + 8, 8, 0xfedc_ba98_7654_3210),
        (BASE + (SIZE as u64) - 8, 8, 0x1122_3344_5566_7788),
        (BASE + (SIZE as u64) - 1, 1, 0x99),
    ];
    for (addr, bytes, data) in patterns {
        let store = Access {
            addr,
            bytes,
            store: true,
            data,
        };
        assert_eq!(direct.respond(store, 0), bytewise.respond(store, 0));
        direct.commit(store);
        bytewise.commit(store);
        let load = Access {
            addr,
            bytes,
            store: false,
            data: 0,
        };
        assert_eq!(direct.respond(load, 0), bytewise.respond(load, 0));
    }
    assert_eq!(direct.ram, bytewise.ram);
    for bad_bytes in [0, 3, 5, 16, SIZE + 8] {
        let bad = Access {
            addr: BASE,
            bytes: bad_bytes,
            store: false,
            data: 0,
        };
        assert!(!bad.dram());
        assert_eq!(direct.respond(bad, 0), (0, true));
        assert_eq!(bytewise.respond(bad, 0), (0, true));
    }
}
