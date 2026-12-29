use super::*;

const AW: Edge<'_> = &[("bus_awvalid", 1), ("bus_awready", 1)];
const W: Edge<'_> = &[("bus_wvalid", 1), ("bus_wready", 1)];
const AR: Edge<'_> = &[("bus_arvalid", 1), ("bus_arready", 1)];
const B: Edge<'_> = &[("bus_bvalid", 1), ("bus_bready", 1)];
const R: Edge<'_> = &[("bus_rvalid", 1), ("bus_rready", 1)];
const REQUESTS: Edge<'_> = &[
    ("bus_awvalid", 1),
    ("bus_awready", 1),
    ("bus_wvalid", 1),
    ("bus_wready", 1),
    ("bus_arvalid", 1),
    ("bus_arready", 1),
];

#[test]
fn axi_lite_checks_each_channel_on_native_and_emitted_rtl() {
    let p = Probe::new("axi_test.syl", "AxiProbe");
    stalls(&p);
    responses(&p);
    roles_and_transparency(&p);
}

fn stalls(p: &Probe) {
    for (valid, ready, field, value) in [
        ("bus_awvalid", "bus_awready", "bus_awaddr", 0xa54),
        ("bus_awvalid", "bus_awready", "bus_awprot", 7),
        ("bus_wvalid", "bus_wready", "bus_wdata", 1 << 63),
        ("bus_wvalid", "bus_wready", "bus_wstrb", 128),
        ("bus_bvalid", "bus_bready", "bus_bresp", 2),
        ("bus_arvalid", "bus_arready", "bus_araddr", 0x81c),
        ("bus_arvalid", "bus_arready", "bus_arprot", 4),
        ("bus_rvalid", "bus_rready", "bus_rdata", 1 << 63),
        ("bus_rvalid", "bus_rready", "bus_rresp", 3),
    ] {
        let offer: Edge<'_> = &[(valid, 1), (field, value)];
        let accept: Edge<'_> = &[(valid, 1), (field, value), (ready, 1)];
        p.check(&[REQUESTS, offer, offer, accept, &[]], None);
        p.check(&[REQUESTS, offer, &[("rst", 1)], &[]], None);
        let channel = valid.trim_start_matches("bus_").to_uppercase();
        p.check(
            &[REQUESTS, offer, &[(field, value)]],
            Some(&format!("{channel} dropped")),
        );
        let name = field.trim_start_matches("bus_").to_uppercase();
        // Include the edge where ready returns.
        for release in 0..=1 {
            p.check(
                &[REQUESTS, offer, &[(valid, 1), (ready, release)]],
                Some(&format!("{name} changed")),
            );
        }
    }
}

fn responses(p: &Probe) {
    // AW and W need not be paired on the same edge.
    p.check(&[AW, AW, W, B, W, B], None);
    p.check(&[W, W, AW, B, AW, B], None);
    p.check(&[W, AR, R, AW, B], None);
    let retire = [B, R].concat();
    let replace = [REQUESTS, &retire].concat();
    p.check(
        &[
            REQUESTS, REQUESTS, REQUESTS, &replace, &retire, &retire, &retire,
        ],
        None,
    );
    for (req, channel) in [(AW, "AW"), (W, "W"), (AR, "AR")] {
        p.check(
            &[req, req, req, req],
            Some(&format!("{channel} tracking capacity exceeded")),
        );
    }
    // Even an unaccepted response needs all corresponding earlier handshakes.
    let no_address = Some("BVALID without accepted AW");
    let no_data = Some("BVALID without accepted W");
    let no_read = Some("RVALID without accepted AR");
    p.check(&[W, &[("bus_bvalid", 1)]], no_address);
    p.check(&[AW, &[("bus_bvalid", 1)]], no_data);
    p.check(&[&[("bus_rvalid", 1)]], no_read);
    p.check(&[W, &[AW, B].concat()], no_address);
    p.check(&[AW, &[W, B].concat()], no_data);
    p.check(&[&[AR, R].concat()], no_read);
    p.check(&[REQUESTS, B, B], no_address);
    p.check(&[REQUESTS, R, R], no_read);
    p.check(&[REQUESTS, &[("rst", 1)], R], no_read);
    p.check(
        &[REQUESTS, &[("bus_bvalid", 1), ("bus_bresp", 1)]],
        Some("BRESP cannot be EXOKAY"),
    );
    p.check(
        &[REQUESTS, &[("bus_rvalid", 1), ("bus_rresp", 1)]],
        Some("RRESP cannot be EXOKAY"),
    );
    p.check(&[&[("bus_rresp", 1), ("bus_bresp", 1)]], None);
}

fn roles_and_transparency(p: &Probe) {
    // Each role ignores the other side's violations, but still checks its own.
    p.check(&[&[("master_bvalid", 1), ("slave_awvalid", 1)], &[]], None);
    p.check(&[&[("master_awvalid", 1)], &[]], Some("AWVALID dropped"));
    p.check(
        &[&[("slave_bvalid", 1)]],
        Some("BVALID without accepted AW"),
    );

    let request: Edge<'_> = &[
        ("up_awaddr", 24),
        ("down_awaddr", 24),
        ("up_awprot", 3),
        ("down_awprot", 3),
        ("up_awvalid", 1),
        ("down_awvalid", 1),
        ("down_awready", 1),
        ("up_awready", 1),
        ("up_wdata", 0x8765_4321),
        ("down_wdata", 0x8765_4321),
        ("up_wstrb", 9),
        ("down_wstrb", 9),
        ("up_wvalid", 1),
        ("down_wvalid", 1),
        ("down_wready", 1),
        ("up_wready", 1),
        ("up_araddr", 72),
        ("down_araddr", 72),
        ("up_arprot", 4),
        ("down_arprot", 4),
        ("up_arvalid", 1),
        ("down_arvalid", 1),
        ("down_arready", 1),
        ("up_arready", 1),
    ];
    let response: Edge<'_> = &[
        ("down_bvalid", 1),
        ("up_bvalid", 1),
        ("down_bresp", 2),
        ("up_bresp", 2),
        ("up_bready", 1),
        ("down_bready", 1),
        ("down_rdata", 0xf00d),
        ("up_rdata", 0xf00d),
        ("down_rresp", 3),
        ("up_rresp", 3),
        ("down_rvalid", 1),
        ("up_rvalid", 1),
        ("up_rready", 1),
        ("down_rready", 1),
    ];
    p.check(&[request, &[request, response].concat(), response], None);
    p.check(&[&[("up_awvalid", 1)], &[]], Some("AWVALID dropped"));
    p.check(&[&[("down_rvalid", 1)]], Some("RVALID without accepted AR"));
}

#[test]
fn invalid_axi_geometry_and_disabled_roles_are_rejected() {
    let file = std_root().join("contract/axi.syl");
    for (params, message) in [
        (&["DATA_W=16"][..], "DATA_W of 32 or 64"),
        (&["COUNT_W=0"][..], "COUNT_W >= 1"),
        (
            &["CHECK_MASTER=false", "CHECK_SLAVE=false"][..],
            "requires a checked role",
        ),
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
        cmd.args(["sim", "--std-root"])
            .arg(std_root())
            .arg(&file)
            .args(["--top", "Axi4LiteContract", "--cycles", "0"]);
        for param in params {
            cmd.args(["--param", param]);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(message), "{stderr}");
    }
}

#[test]
fn neither_role_can_be_driven_through_an_axi_tap() {
    let work = SimulationDir::new("axi_tap");
    for field in ["awvalid", "rvalid"] {
        let source = format!(
            "use std.bus.Axi4Lite
            cell Bad(bus: in Axi4Lite<8, 32>.tap) {{ bus.{field} := 1 }}"
        );
        fs::write(work.0.join("bad_test.syl"), source).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&work.0)
            .args(["check", "--std-root"])
            .arg(std_root())
            .arg("bad_test.syl")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(&format!("bus.{field} is not drivable")),
            "{stderr}"
        );
    }
}
