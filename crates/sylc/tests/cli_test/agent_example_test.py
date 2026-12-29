"""Exercise the offline example against a real report and stale variants."""

import copy
import importlib.util
import json
import subprocess
import sys
import tempfile
from pathlib import Path


def exercise(project, agent, compiler):
    def run(*args, expected):
        result = subprocess.run(
            [compiler, "--no-std", "--diagnostics-format=json", *args],
            cwd=project,
            capture_output=True,
        )
        assert result.returncode == expected, result
        return result

    def unexpected_query(*args):
        raise AssertionError(f"Agent requested unadvertised guidance for {args}")

    def missing_guide(*args):
        # Simulate a compiler that no longer recognizes an advertised code.
        assert args == ("explain", agent.CODE)
        result = run("explain", "E_UNKNOWN", "--json", expected=1)
        assert json.loads(result.stderr)["diagnostics"][0]["code"] == "E_EXPLAIN"
        raise RuntimeError(result.stderr)

    def refuse(report, query, available=(agent.CODE,)):
        before = path.read_bytes()
        snapshot = copy.deepcopy(report)
        try:
            agent.repair(path, report, available, query)
        except agent.Unresolved as problem:
            assert problem.report == snapshot
        else:
            raise AssertionError(f"Agent accepted {snapshot}")
        assert path.read_bytes() == before

    (project / "syl.toml").write_text(
        "[paths]\nworkspace_roots = ['src']\n", encoding="utf-8"
    )
    path = project / agent.FILE
    path.parent.mkdir()
    path.write_bytes(agent.SOURCE)
    original = json.loads(run("check", expected=1).stderr)
    (issue,) = original["diagnostics"]
    assert issue["code"] == agent.CODE and issue["related"]
    refuse(original, unexpected_query, available=[])
    refuse(original, missing_guide)
    refuse(dict(original, diagnostics=[issue, issue]), unexpected_query)
    for code in (None, "E_UNKNOWN"):
        refuse(dict(original, diagnostics=[dict(issue, code=code)]), unexpected_query)
    uncoded = copy.deepcopy(original)
    del uncoded["diagnostics"][0]["code"]
    refuse(uncoded, unexpected_query)

    guide = json.loads(run("explain", agent.CODE, "--json", expected=0).stdout)
    refuse(original, lambda *_: dict(guide, code="E_OTHER"))
    for mutation in (
        {"related": []},
        {"location": None},
        {"location": dict(issue["location"], file="unrelated.syl")},
        {"location": dict(issue["location"], uri="file:///elsewhere")},
        {"location": dict(issue["location"], byte_start=-1)},
        {"location": dict(issue["location"], start_line=42)},
    ):
        stale = dict(original, diagnostics=[dict(issue, **mutation)])
        refuse(stale, lambda *_: guide)
    path.write_bytes(agent.SOURCE + b"// edited after check\n")
    refuse(original, lambda *_: guide)

    # An edit that only removes the structural diagnostic must still fail verification.
    path.write_bytes(agent.SOURCE.replace(b"y := not x\n    y := not x", b"y := x"))
    run("check", expected=0)
    suite = run("test", "--json", "--cycles", "4", "--reset-cycles", "1", expected=1)
    (case,) = json.loads(suite.stdout)["tests"]
    assert case["status"] == "FAIL" and case["failure_cycle"] == 2, case


if __name__ == "__main__":
    spec = importlib.util.spec_from_file_location("diagnose", sys.argv[1])
    agent = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(agent)
    with tempfile.TemporaryDirectory(prefix="syl-agent-test-") as tmp:
        exercise(Path(tmp), agent, Path(sys.argv[2]).resolve())
