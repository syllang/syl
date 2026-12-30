use super::*;

#[test]
fn second_marker_transition_in_the_same_lane_is_rejected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let first = payload(DEFAULT_SEED, 0, 2);
    let repeated = payload(DEFAULT_SEED, 0, 4);
    assert_ne!(first, repeated);
    let contents = FIXTURE.replace(
        "marker := 0",
        &format!("marker := (q eq {first}) or (q eq {repeated})"),
    );
    let (design, _) = source(dir.path(), "extra_marker", &contents)?;
    let ports = Ports::bind(&design)?;
    let fast = FastProgram::new(&design)?;
    let stimulus = Stimulus::new(1, 5, DEFAULT_SEED);
    let (scalar, _) = cpu::Cpu::new(&design, 1, "scalar", &fast).run(&ports, &stimulus, true)?;
    let (batch, _) = cpu::Cpu::new(&design, 1, "batch_cpu", &fast).run(&ports, &stimulus, true)?;
    let probe = Probe { lane: 0, edge: 2, trigger: first };
    let mut report = Vec::new();
    assert!(compare(&batch, Some(&scalar), &stimulus, &[probe], true, "batch_cpu", &mut report).is_err());
    let report = String::from_utf8(report)?;
    let lane: Json = serde_json::from_str(report.lines().next().ok_or("missing lane report")?)?;
    assert_eq!(lane["status"], "incorrect");
    assert!(lane["conformance_first_diff"].is_null());
    assert_eq!(lane["mutation_first_diff"]["edge"], 2);
    assert_eq!(lane["mutation_schedule_first_diff"]["edge"], 4);
    assert_eq!(lane["mutation_schedule_first_diff"]["port"], "marker");
    Ok(())
}
