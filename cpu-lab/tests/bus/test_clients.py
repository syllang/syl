from test_sim import Sim, ROOT, SYLC
import subprocess as sp


def client_test(path, top, width):
    file = "client" if top == "BusClient" else "variants"
    sim = Sim(path, top, f"interconnect/{file}.syl", A=width, W=width, I=5)
    size = 2 if width == 32 else 3
    full = (1 << (width // 8)) - 1
    for n in range(12):
        addr = (1 << (width - 1)) + 8*n
        token = 31 - n
        data = addr | 3
        sent = addr | 7
        write = int(n % 3 != 0)
        mask = 3 if n % 3 == 1 else full
        fail = int(n >= 6)
        first = sim.tick(cmd_valid=1, cmd_write=write, cmd_addr=addr, cmd_id=token,
                         cmd_mask=mask, cmd_data=sent)
        assert first["cmd_ready"] and not first["rsp_valid"]
        if top == "BusClient":
            order = (["aw", "w"] if n % 2 else ["w", "aw"]) if write else ["ar"]
            for c in order:
                for wait in range(5):
                    x = sim.tick(**{"axi_" + c + "ready": int(wait == 4)})
                    assert not x["cmd_ready"] and not x["rsp_valid"]
                    key = "axi_" + c
                    assert x[key + "valid"]
                    if c == "w":
                        assert x["axi_wdata"] == sent and x["axi_wstrb"] == mask and x["axi_wlast"]
                    else:
                        assert x[key+"addr"] == addr and x[key+"id"] == token
                        assert x[key+"len"] == 0 and x[key+"size"] == size and x[key+"burst"] == 1
                    if c == order[-1] and write:
                        assert not x["axi_" + order[0] + "valid"]
            key = "axi_b" if write else "axi_r"
            response = {key+"valid": 1, key+"id": token ^ int(n >= 9), key+"resp": 2*int(6 <= n < 9)}
            if not write:
                response |= {"axi_rdata": data, "axi_rlast": 1}
        elif top == "WishboneClient":
            for wait in range(1 if n % 2 else 9):
                done = wait == (0 if n % 2 else 8)
                x = sim.tick(ack=int(done and not fail), err=int(done and fail), dat_r=data)
                assert x["cyc"] and x["stb"] and x["adr"] == addr >> size
                assert x["we"] == write and x["sel"] == mask and x["dat_w"] == sent
            response = {}
        else:
            d = dict(d_valid=1, d_source=token ^ int(n >= 10), d_data=data, d_size=size,
                     d_opcode=1-write, d_denied=int(6 <= n <= 8), d_corrupt=int(n in (6, 9)))
            for wait in range(4):
                x = sim.tick(a_ready=int(wait == 3), **(d if wait == 3 and n % 2 else {}))
                assert x["a_valid"] and x["a_source"] == token and x["a_address"] == addr
                assert x["a_opcode"] == (int(mask != full) if write else 4)
                assert x["a_mask"] == mask and x["a_data"] == sent and x["a_size"] == size
                assert x["d_ready"] and not x["a_corrupt"] and not x["a_param"]
            if not n % 2:
                assert not sim.tick()["a_valid"]
                assert sim.tick(**d)["d_ready"]
            response = {}
        for i in range(10):
            x = sim.tick(**response, rsp_ready=int(i == 9))
            assert x["rsp_valid"] and not x["cmd_ready"] and x["rsp_id"] == token
            assert x["rsp_data"] == (0 if write else data)
            assert x["rsp_err"] == fail
            if top == "BusClient":
                assert x[key+"ready"] == int(i == 9)
            elif top == "WishboneClient":
                assert not (x["cyc"] or x["stb"])
            else:
                assert not (x["a_valid"] or x["d_ready"])
    sim.finish()


def config_test():
    for top, param in [("AxiPair", "J=8"), ("BusClient", "W=16"),
                       ("WishboneClient", "S=3"), ("TileLinkClient", "W=128")]:
        result = sp.run([SYLC, "sim", "--package-root", str(ROOT), str(ROOT / "interconnect"),
                         "--top", top, "--param", param], capture_output=True, text=True)
        assert result.returncode and top.split("Client")[0].replace("AxiPair", "AXI").replace(
            "TileLink", "TL-UL") in result.stderr, result.stderr
        print(f"Rejected {top} {param}")
