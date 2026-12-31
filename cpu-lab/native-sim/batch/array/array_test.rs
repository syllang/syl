use super::*;

fn input(data: u32, valid: bool, ready: bool, reset: bool) -> oracle::Input {
    let mut payload = [0; PACKED];
    payload[0] = (u64::from(data) << 9) | 1;
    oracle::Input {
        reset,
        tags: [42, 0],
        payload,
        valid: u64::from(valid),
        ready: u64::from(ready),
        key: 0,
    }
}

#[test]
fn reference_models_reset_bypass_stall_refill_and_drain() {
    let mut oracle = oracle::LaneArray::default();
    let wrapped = oracle.edge(&input(u32::MAX, true, true, true), false);
    assert_eq!(wrapped[0] & ((1 << 41) - 1), (42 << 1) | 1);
    assert_eq!(wrapped[PACKED] & 1, 1);
    assert_eq!(wrapped[PACKED + 1] & 1, 1);

    let captured = oracle.edge(&input(7, true, false, false), true);
    assert_eq!(captured[0] & ((1 << 41) - 1), (8 << 9) | (42 << 1) | 1);
    assert_eq!(captured[PACKED + 1] & 1, 0);
    assert_eq!(captured[PACKED + 2], 1);

    let stalled = oracle.edge(&input(55, false, false, false), false);
    assert_eq!(stalled[0], captured[0]);
    assert_eq!(stalled[PACKED] & 1, 1);
    assert_eq!(stalled[PACKED + 2], 0);

    let replaced = oracle.edge(&input(20, true, true, false), false);
    assert_eq!(replaced[0] & ((1 << 41) - 1), (21 << 9) | (42 << 1) | 1);
    let drained = oracle.edge(&input(30, false, true, false), false);
    assert_eq!(drained[0] & ((1 << 41) - 1), (31 << 9) | (42 << 1) | 1);
    assert_eq!(drained[PACKED] & 1, 0);
}

#[test]
fn sliced_engine_ports_match_reference_ports() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (design, _) = source(dir.path(), "0")?;
    let ports = Ports::bind(&design)?;
    let program = FastProgram::new(&design)?;
    let work = Work {
        ports: &ports,
        batch: 3,
        cycles: 8,
        seed: DEFAULT_SEED,
    };
    let mut log = Vec::new();
    for engine in ["scalar", "batch_cpu", "fast_batch_cpu"] {
        let (capture, _, _, _) = work.cpu(&design, &program, engine, true)?;
        compare(&work, &capture, engine, false, &[], &mut log)?;
    }
    // CUDA generation participates in this test without compiling or launching
    // a CUDA program. Device execution is a separate acceptance stage.
    syl_sim::gpu_cuda::try_generate_cuda(&design, Default::default())?;
    Ok(())
}

#[test]
fn checker_reports_last_partial_payload_limb_before_later_marker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (design, _) = source(dir.path(), "0")?;
    let ports = Ports::bind(&design)?;
    let program = FastProgram::new(&design)?;
    let work = Work {
        ports: &ports,
        batch: 3,
        cycles: 5,
        seed: DEFAULT_SEED,
    };
    let (mut capture, _, _, _) = work.cpu(&design, &program, "batch_cpu", true)?;
    // On lane 1, first corrupt the top bit of the 656-bit packed result, then
    // corrupt the marker on a later edge. Check raw location and first ordering.
    capture.samples[2 * work.batch + 1].words[10] ^= 1 << 15;
    capture.samples[3 * work.batch + 1].words[OUTPUT_WORDS - 1] = 1;
    let mut log = Vec::new();
    assert!(compare(&work, &capture, "batch_cpu", false, &[], &mut log).is_err());
    let report = String::from_utf8(log)?;
    let row: Json = serde_json::from_str(report.lines().nth(1).ok_or("missing second lane")?)?;
    let error = &row["first_error"];
    assert_eq!(row["lane"], 1);
    assert_eq!(error["edge"], 3);
    assert_eq!(error["port"], "out_streams_payload");
    assert_eq!(error["limb"], 10);
    assert_eq!(
        error["expected"].as_u64().unwrap() ^ error["actual"].as_u64().unwrap(),
        1 << 15
    );
    assert_eq!(row["first_marker"]["edge"], 4);
    Ok(())
}

#[test]
fn direct_top_preserves_wrapper_cpu_results_and_rejects_wide_wrapper_in_cuda() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (direct, _) = source(&dir.path().join("direct"), "0")?;
    let (wrapper, _) = load_source(
        &dir.path().join("wrapper"),
        &format!("{ARRAY}\n{WRAPPER}"),
        "LaneArrayStudy",
        &[],
    )?;
    let direct_ports = Ports::bind(&direct)?;
    let wrapper_ports = Ports::bind(&wrapper)?;
    assert_eq!(
        direct_ports.inputs.map(|p| p.base),
        wrapper_ports.inputs.map(|p| p.base)
    );
    assert_eq!(
        direct_ports.outputs.map(|(base, _)| base),
        wrapper_ports.outputs.map(|(base, _)| base)
    );
    let direct_program = FastProgram::new(&direct)?;
    let wrapper_program = FastProgram::new(&wrapper)?;
    for engine in ["scalar", "batch_cpu", "fast_batch_cpu"] {
        let direct_run = Work {
            ports: &direct_ports,
            batch: 3,
            cycles: 8,
            seed: DEFAULT_SEED,
        };
        let wrapper_run = Work {
            ports: &wrapper_ports,
            batch: 3,
            cycles: 8,
            seed: DEFAULT_SEED,
        };
        let (direct_trace, _, _, _) = direct_run.cpu(&direct, &direct_program, engine, true)?;
        let (wrapper_trace, _, _, _) = wrapper_run.cpu(&wrapper, &wrapper_program, engine, true)?;
        for (index, (left, right)) in direct_trace
            .samples
            .iter()
            .zip(&wrapper_trace.samples)
            .enumerate()
        {
            assert_eq!(left.words, right.words, "{engine}: sample {index}");
        }
    }
    let rejection = syl_sim::gpu_cuda::try_generate_cuda(&wrapper, Default::default()).unwrap_err();
    assert!(
        rejection.contains("wide unsliced expression"),
        "{rejection}"
    );
    Ok(())
}
