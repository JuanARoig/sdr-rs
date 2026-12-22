"""Regression tests for generation and reuse of the compiler snapshot."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import generate
import update


class WorkflowTests(unittest.TestCase):
    def test_rust_or_extractor_changes_require_compilation(self):
        for name in (
            "src/dsp.rs",
            "tests/io.rs",
            "Cargo.lock",
            "assets/plan.json",
            "android/UsbActivity.java",
            *update.MIR_OUTPUTS,
            *update.MIR_TOOLS,
        ):
            old = {name: "a"}
            with self.subTest(name=name):
                self.assertTrue(update.needs_export(old, {name: "b"}))
                self.assertTrue(update.needs_export(old, {}))
                self.assertTrue(update.needs_export({}, old))

    def test_proof_and_display_changes_reuse_compiler_data(self):
        old = {"src/dsp.rs": "a"}
        for name in (
            "verification/Radio/New.lean",
            "verification/Radio.lean",
            "verification/tools/generate.py",
            "ipad/App/Radio.swift",
            "ipad/Receiver.h",
        ):
            self.assertFalse(update.needs_export(old, {**old, name: "b"}), name)

    def test_modules_are_discovered_and_sorted(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(
            generate, "bindings", return_value=""
        ):
            here = Path(tmp)
            subdir = here / "Radio/More"
            subdir.mkdir(parents=True)
            (subdir / "Extra.lean").touch()
            (here / "Radio/Alpha.lean").touch()
            root = generate.outputs(here)[here / "Radio.lean"]
            self.assertEqual(
                root.splitlines()[1:],
                [
                    "import Radio.Alpha",
                    "import Radio.Bindings",
                    "import Radio.More.Extra",
                ],
            )
            (subdir / "Bad.Name.lean").touch()
            with self.assertRaises(ValueError):
                generate.outputs(here)

    def test_unsupported_modes_fail_closed(self):
        for modes in ([], [42], ["NFM", "malformed"], ["WFM, .AM"]):
            with self.subTest(modes=modes), self.assertRaises(ValueError):
                generate.mode_list(modes)

    def test_ambiguous_or_missing_declarations_fail(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "source"
            for count in (0, 2):
                path.write_text("value = 5\\n" * count)
                with self.assertRaises(ValueError):
                    generate.one(path, r"^value = (\\d+)$")
