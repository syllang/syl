from test_monitor import drive, fire, payload
from test_sim import Sim

BASE = 0x80000000
UART = 0xBFD00000


def target_test(path):
    sim = Sim(path, "BoardTarget", "interconnect/target.syl", I=9)

    def burst(addr, wr, count, code, size=2, kind=1, error=-1, strobe=5):
        token = 0x1ff if wr else 0x100
        requests = {"aw" if wr else "ar": [(token, addr, count-1, size, kind)]}
        if wr:
            requests["w"] = [(i+0x61, strobe, int(i+1 == count)) for i in range(count)]
        index, stall, answered = 0, 0, 0
        response = "b" if wr else "r"
        prefix = "bus_" + response
        effects = not code or error >= 0
        for cycle in range(count*35 + 50):
            pins = {}
            for channel, queue in requests.items():
                if queue and (channel != "aw" or cycle > 1):
                    drive(pins, "bus", channel, queue[0])
            ready = int(cycle % 4 == 3)
            x = sim.tick(**pins, **{prefix + "ready": int(stall >= 12)}, ram_ready=ready,
                         ram_rdata=0xface0000 + index, ram_err=int(index == error),
                         rx_data=0x63, rx_valid=ready, tx_ready=ready)
            for channel, queue in requests.items():
                if fire(x, "bus", channel):
                    queue.pop(0)
            if x["ram_valid"]:
                assert effects and BASE <= addr < BASE + 0x800000
                assert x["ram_bank"] == int(addr >= BASE + 0x400000)
                assert x["ram_word"] == (addr >> 2) % (1 << 20) + index
                assert x["ram_mask"] == (strobe if wr else 15) and x["ram_write"] == wr
                if wr:
                    assert x["ram_wdata"] == index + 0x61
                index += ready
            if x["tx_valid"] or x["rx_ready"]:
                assert effects and addr == UART and x["tx_valid"] == wr
                assert x["rx_ready"] == 1-wr and (not wr or x["tx_data"] == 0x61)
                index += ready
            if x[prefix + "valid"]:
                status = code if error < 0 or wr else 2*int(answered == error)
                value = 0 if status else (0x63 if addr == UART else 0xface0000 + answered)
                expected = (token, status) if wr else (token, value, status, int(answered+1 == count))
                assert payload(x, "bus", response) == expected, (hex(addr), expected, x)
                stall += 1
                if x[prefix + "ready"]:
                    answered += 1
                    stall = 0
                    if wr or answered == count:
                        assert not any(requests.values())
                        assert index == (count if effects else 0)
                        return
        raise AssertionError(("timeout", hex(addr), wr))

    for wr in (0, 1):
        burst(BASE + 0x3ffff0, wr, 4, 0)
        burst(BASE + 0x400000, wr, 3, 2, error=1)
        burst(BASE + 0x400000, wr, 1, 0)
        burst(BASE + 0xffc, wr, 2, 2)
        burst(BASE + 1, wr, 1, 2)
        burst(BASE, wr, 1, 2, size=1)
        for kind in (0, 2, 3):
            burst(BASE, wr, 1, 2, kind=kind)
        burst(BASE + 0x800000, wr, 4, 3)
        burst(UART + 0x400, wr, 1, 3)
        burst(UART + 0x3fc, wr, 1, 2)
        burst(UART, wr, 2, 2)
        burst(UART, wr, 1, 0, strobe=1)
    burst(UART, 1, 1, 2, strobe=2)
    burst(BASE + 0xc00, 1, 256, 0)
    burst(BASE + 0xc00, 0, 256, 0)
    sim.finish()


def board_test(path):
    sim = Sim(path, "BusBoard", "interconnect/board.syl")
    memory = {0: 0x11223344, 1: 0x55667788}
    tx = []
    for addr, data, mask, expected in [
        (BASE + 8, 0xAABBCCDD, 5, [0, 0]),
        (BASE + 0x400008, 0xFFEEDDCC, 10, [0, 0]),
        (BASE + 8, None, 0, [0x11BB33DD]*2),
        (BASE + 0x400008, None, 0, [0xFF66DD88]*2),
        (UART, 0x42, 1, [0, 0]),
        (UART + 4, None, 0, [1, 1]),
        (0, None, 0, [0, 0]),
        (BASE + 8, None, 0, [0x11BB33DD]*2),
    ]:
        active = [True, True]
        count = [0, 0]
        bank = int(addr >= BASE + 0x400000)
        for cycle in range(180):
            pins = {}
            for i, p in enumerate(("a_", "b_")):
                if cycle == 0:
                    pins.update({p+"cmd_valid": 1, p+"cmd_id": 7, p+"cmd_data": data or 0,
                                 p+"cmd_write": int(data is not None), p+"cmd_addr": addr,
                                 p+"cmd_mask": mask})
                pins[p+"rsp_ready"] = int(cycle >= 45)
            x = sim.tick(**pins, ram_ready=int(cycle%5 == 0), ram_rdata=memory[bank],
                         tx_ready=int(addr != UART or cycle >= 28))
            if x["ram_valid"] and x["ram_ready"]:
                assert x["ram_bank"] == bank and x["ram_word"] == 2
                if x["ram_write"]:
                    for j in range(4):
                        if x["ram_mask"] & (1 << j):
                            lane = 255 << (8*j)
                            memory[bank] = (memory[bank] & ~lane) | (x["ram_wdata"] & lane)
            if x["tx_valid"] and x["tx_ready"]:
                tx.append(x["tx_data"])
            for i, p in enumerate(("a_", "b_")):
                if cycle == 0:
                    assert x[p+"cmd_ready"]
                if x[p+"rsp_valid"]:
                    assert active[i] and x[p+"rsp_id"] == 7
                    assert x[p+"rsp_err"] == int(not addr) and x[p+"rsp_data"] == expected[i]
                    count[i] += 1
                    if x[p+"rsp_ready"]:
                        active[i] = False
            if not any(active):
                break
        assert not any(active) and max(count) > 1
    assert tx == [0x42, 0x42]
    sim.finish()
