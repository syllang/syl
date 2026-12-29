from __future__ import annotations

import importlib.util
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "check_public_api.py"
SPEC = importlib.util.spec_from_file_location("check_public_api", SCRIPT)
assert SPEC and SPEC.loader
api = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(api)

OLD = "core|method|core::Clock::pin|fn(self: &Self) -> Pin"
NEW = "core|method|core::Clock::pin|fn(self: &Self) -> Option<Pin>"
KEPT = "core|struct|core::Clock|public"
POLICY = f"""# Public API Consumers

## core

Used in simulators.

## Item-Level Surface Consumers

Notes outside the generated block must survive regeneration.

{api.CONSUMER_START}
- `{OLD}` - Specific to the removed signature.
- `{KEPT}` - Used by `ClockTree` to trace clock domains.
{api.CONSUMER_END}

## Appendix

Review records with the compiler team.
"""


class ConsumerPolicyTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.consumers = Path(tmp.name) / "consumers.md"
        self.snapshot = Path(tmp.name) / "snapshot.txt"
        paths = patch.multiple(api, CONSUMERS=self.consumers, SNAPSHOT=self.snapshot)
        paths.start()
        self.addCleanup(paths.stop)
        self.consumers.write_text(POLICY)
        self.snapshot.write_text(OLD + "\n" + KEPT + "\n")

    def test_regeneration_preserves_specific_notes_and_only_refreshes_changed_items(self):
        self.assertEqual(api.render_consumers([OLD, KEPT]), POLICY)
        updated = api.render_consumers([NEW, KEPT])
        expected = POLICY.replace(
            f"- `{OLD}` - Specific to the removed signature.",
            f"- `{NEW}` - Used in simulators.",
        )
        self.assertEqual(updated, expected)
        self.consumers.write_text(updated)
        self.assertEqual(api.render_consumers([NEW, KEPT]), updated)
        api.validate_consumers([NEW, KEPT])

    def test_only_the_managed_block_can_satisfy_an_entry(self):
        self.consumers.write_text(POLICY + f"- `{NEW}` - Outside.\n")
        with self.assertRaisesRegex(SystemExit, "missing item-level"):
            api.validate_consumers([OLD, NEW, KEPT])
        with self.assertRaisesRegex(SystemExit, "stale"):
            api.validate_consumers([KEPT])

    def test_refuses_to_overwrite_ambiguous_or_invalid_notes(self):
        for bad in (
            POLICY.replace(api.CONSUMER_END, ""),
            POLICY.replace(api.CONSUMER_START, ""),
            POLICY.replace(OLD, KEPT),
            POLICY.replace("Specific to the removed signature.", ""),
            POLICY.replace(api.CONSUMER_START, api.CONSUMER_START * 2),
            api.CONSUMER_END + "\n" + api.CONSUMER_START,
        ):
            with self.subTest(policy=bad):
                self.consumers.write_text(bad)
                with self.assertRaises(SystemExit):
                    api.render_consumers([NEW, KEPT])
                self.assertEqual(self.consumers.read_text(), bad)

    def test_failed_bless_does_not_replace_either_snapshot(self):
        before = self.snapshot.read_text()
        for records in ([NEW], [*api.SIGNATURE_GUARDS, "unknown|struct|T|public"]):
            with self.subTest(records=records), patch.object(
                api, "current_surface", return_value=records
            ), patch("sys.argv", ["check_public_api.py", "--bless"]):
                with self.assertRaises(SystemExit):
                    api.main()
                self.assertEqual(self.snapshot.read_text(), before)
                self.assertEqual(self.consumers.read_text(), POLICY)

    def test_rejects_unjustified_new_crate(self):
        with self.assertRaisesRegex(SystemExit, "consumer description for extra"):
            api.render_consumers(["extra|struct|extra::Item|public"])

    def test_check_and_bless_are_exclusive(self):
        with patch("sys.argv", ["check_public_api.py", "--check", "--bless"]), patch(
            "sys.stderr"
        ), self.assertRaises(SystemExit) as err:
            api.main()
        self.assertEqual(err.exception.code, 2)


class RustdocLayoutTests(unittest.TestCase):
    def contract_surface(self, source):
        with tempfile.TemporaryDirectory() as tmp:
            workspace = Path(tmp)
            (workspace / "Cargo.toml").write_text(
                '[package]\nname = "probe-api"\nversion = "0.1.0"\nedition = "2024"\n'
                '[lib]\nname = "contract"\npath = "lib.rs"\n'
            )
            (workspace / "lib.rs").write_text(source)
            target = workspace / "separate output"
            stale = target / "doc"
            stale.mkdir(parents=True)
            for name in ("contract", "probe-api"):
                (stale / f"{name}.json").write_text("stale")
            env = {
                "CARGO_TARGET_DIR": str(target),
                "CARGO_BUILD_TARGET": "embedded-unavailable-in-ci",
                "CARGO_NET_OFFLINE": "true",
            }
            with patch.dict(os.environ, env), patch.object(api, "WORKSPACE", workspace):
                return api.current_surface()

    def test_cross_build_cannot_read_a_stale_default_target_snapshot(self):
        records = self.contract_surface("pub struct Current;\n")
        self.assertIn("probe-api|struct|contract::Current|public", records)

    def test_associated_equalities_and_bounds_survive_rustdoc_extraction(self):
        records = self.contract_surface("""
            pub trait Family<X> { type Value<T>; type Error; }

            pub fn convert(x: impl Family<u8, Value<u16> = Option<i32>, Error: Send + Sync>)
                -> impl Iterator<Item = Result<u8, u16>>
            {
                std::iter::empty::<Result<u8, u16>>()
            }

            pub fn consume(x: &dyn Iterator<Item = u32>) {}
        """)
        self.assertIn(
            "probe-api|function|contract::convert|fn(x: impl Family<u8, "
            "Value<u16> = Option<i32>, Error: Send + Sync>) -> impl Iterator<Item = Result<u8, u16>>",
            records,
        )
        self.assertIn(
            "probe-api|function|contract::consume|fn(x: &dyn Iterator<Item = u32>)",
            records,
        )

    def test_associated_constants_and_unknown_binding_forms(self):
        item = {"name": "SIZE", "binding": {"equality": {"constant": {"expr": "32"}}}}
        self.assertEqual(api.associated_constraint(item), "SIZE = 32")
        with self.assertRaisesRegex(SystemExit, "unsupported rustdoc associated binding"):
            api.associated_constraint({"name": "Item", "binding": {"unknown": {}}})

    def test_callable_traits_retain_inputs_and_return_types(self):
        records = self.contract_surface("""
            pub fn visit(include: impl FnMut(&str, u32) -> bool, done: &dyn Fn()) {}
            pub fn map(f: impl FnOnce(u16) -> Option<u32>) {}
        """)
        self.assertIn(
            "probe-api|function|contract::visit|"
            "fn(include: impl FnMut(&str, u32) -> bool, done: &dyn Fn())",
            records,
        )
        self.assertIn(
            "probe-api|function|contract::map|fn(f: impl FnOnce(u16) -> Option<u32>)",
            records,
        )
