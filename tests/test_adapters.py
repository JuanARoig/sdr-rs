"""Run with python3 tests/test_adapters.py. No libraries are loaded."""

import struct
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import adapters


class AdapterArchitecture(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "receiver"

    def test_thin_and_universal_macos(self):
        self.path.write_bytes(struct.pack("<II", 0xFEEDFACF, 0x0100000C))
        self.assertEqual(adapters.architectures(self.path), {"arm64"})
        with patch.object(adapters.platform, "machine", return_value="x86_64"):
            with self.assertRaisesRegex(SystemExit, "matching x86_64"):
                adapters.check_arch(self.path)
            self.path.write_bytes(
                struct.pack(">II", 0xCAFEBABE, 2)
                + struct.pack(">I16xI16x", 0x01000007, 0x0100000C)
            )
            self.assertEqual(adapters.check_arch(self.path), "x86_64")

    def test_windows_and_linux(self):
        self.path.write_bytes(b"MZ" + bytes(58) + struct.pack("<I4sH", 64, b"PE\0\0", 0x8664))
        self.assertEqual(adapters.architectures(self.path), {"x86_64"})
        self.path.write_bytes(b"\x7fELF\x02\x01" + bytes(12) + struct.pack("<H", 183))
        self.assertEqual(adapters.architectures(self.path), {"arm64"})

    def test_reject_incomplete_universal_binary(self):
        self.path.write_bytes(struct.pack(">II", 0xCAFEBABE, 2))
        with self.assertRaisesRegex(SystemExit, "Invalid universal"):
            adapters.architectures(self.path)


if __name__ == "__main__":
    unittest.main()
