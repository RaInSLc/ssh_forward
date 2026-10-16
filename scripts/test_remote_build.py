"""Offline regression coverage for remote artifact delivery."""
import hashlib
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("remote_build", Path(__file__).with_name("remote-build.py"))
remote = importlib.util.module_from_spec(spec)
spec.loader.exec_module(remote)


class ArtifactTests(unittest.TestCase):
    def fixture(self, directory, content=b"package"):
        (directory / "SSH Forward.deb").write_bytes(content)
        digest = hashlib.sha256(b"package").hexdigest()
        (directory / "SHA256SUMS").write_text(f"{digest}  ./SSH Forward.deb\n", encoding="utf-8")

    def test_verified_download_is_published_without_overwriting_previous(self):
        with tempfile.TemporaryDirectory() as root:
            local = Path(root)
            old = local / "previous.deb"
            old.write_bytes(b"previous")
            with patch.object(remote, "run", side_effect=lambda *args: self.fixture(Path(args[-1]))):
                result = remote.fetch_artifacts("host", "base", "run", local)
            self.assertEqual((result / "SSH Forward.deb").read_bytes(), b"package")
            self.assertEqual(old.read_bytes(), b"previous")
            self.assertFalse(list(local.glob(".download-*")))

    def test_corrupt_download_is_removed_and_previous_delivery_survives(self):
        with tempfile.TemporaryDirectory() as root:
            local = Path(root)
            old = local / "previous.deb"
            old.write_bytes(b"previous")
            with patch.object(remote, "run", side_effect=lambda *args: self.fixture(Path(args[-1]), b"corrupt")):
                with self.assertRaisesRegex(RuntimeError, "Checksum mismatch"):
                    remote.fetch_artifacts("host", "base", "run", local)
            self.assertEqual(list(local.iterdir()), [old])

    def test_interrupted_download_does_not_publish(self):
        with tempfile.TemporaryDirectory() as root:
            local = Path(root)
            with patch.object(remote, "run", side_effect=RuntimeError("connection lost")):
                with self.assertRaisesRegex(RuntimeError, "connection lost"):
                    remote.fetch_artifacts("host", "base", "run", local)
            self.assertEqual(list(local.iterdir()), [])

    def test_manifest_rejects_paths_duplicates_unlisted_and_empty(self):
        digest = hashlib.sha256(b"package").hexdigest()
        for manifest in ["", "invalid", f"{digest}  ../escape.deb\n",
                         f"{digest}  C:escape.deb\n",
                         f"{digest}  SSH Forward.deb\n{digest}  SSH Forward.deb\n"]:
            with self.subTest(manifest=manifest), tempfile.TemporaryDirectory() as root:
                directory = Path(root)
                self.fixture(directory)
                (directory / "SHA256SUMS").write_text(manifest, encoding="utf-8")
                with self.assertRaises(RuntimeError):
                    remote.verify_artifacts(directory)
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root)
            self.fixture(directory)
            (directory / "extra.deb").write_bytes(b"extra")
            with self.assertRaisesRegex(RuntimeError, "Unlisted"):
                remote.verify_artifacts(directory)


if __name__ == "__main__":
    unittest.main()
