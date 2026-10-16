"""Upload allowlisted working-tree source, build on Linux, fetch and verify artifacts."""
import argparse
import datetime
import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import shlex
import subprocess
import tarfile
import tempfile
import uuid

ROOT = Path(__file__).resolve().parents[1]


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def verify_artifacts(directory):
    entries = (directory / "SHA256SUMS").read_text(encoding="utf-8").splitlines()
    if not entries:
        raise RuntimeError("Empty artifact manifest")
    seen = set()
    for line in entries:
        parts = line.split(maxsplit=1)
        if len(parts) != 2 or not re.fullmatch(r"[0-9a-fA-F]{64}", parts[0]):
            raise RuntimeError("Invalid checksum manifest")
        expected, name = parts
        name = name.removeprefix("./")
        if "/" in name or "\\" in name or ":" in name or not name.endswith(".deb") or name in seen:
            raise RuntimeError("Invalid or duplicate artifact path")
        seen.add(name)
        artifact = directory / name
        if artifact.is_symlink() or not artifact.is_file():
            raise RuntimeError(f"Missing or invalid artifact: {name}")
        digest = hashlib.sha256()
        with artifact.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
        if digest.hexdigest() != expected.lower():
            raise RuntimeError(f"Checksum mismatch: {name}")
    actual = {path.name for path in directory.iterdir()}
    if actual != seen | {"SHA256SUMS"}:
        raise RuntimeError("Unlisted artifacts in download")


def fetch_artifacts(host, base, build_id, local):
    # Stage on the same filesystem; publish only after the entire download verifies.
    with tempfile.TemporaryDirectory(prefix=".download-", dir=local) as staging:
        directory = Path(staging)
        run("scp", "-r", f"{host}:{base}/artifacts/{build_id}/.", str(directory))
        verify_artifacts(directory)
        destination = local / f"verified-{uuid.uuid4().hex[:12]}"
        directory.rename(destination)
    return destination


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["setup", "build", "fetch"])
    parser.add_argument("--host", required=True, help="SSH config alias or user@host")
    parser.add_argument("--run-id")
    args = parser.parse_args()
    if not re.fullmatch(r"[A-Za-z0-9_.@-]+", args.host) or args.host.startswith("-"):
        parser.error("Invalid SSH host")
    build_id = args.run_id or (datetime.datetime.now().strftime("%Y%m%d-%H%M%S") + "-" + uuid.uuid4().hex[:8])
    if not re.fullmatch(r"[A-Za-z0-9-]+", build_id):
        parser.error("Invalid run ID")
    if args.action == "fetch" and not args.run_id:
        parser.error("fetch requires --run-id")
    base = "ssh-forward-build"
    proxy_env = " ".join(f"{key}={shlex.quote(os.environ[key])}" for key in ("http_proxy", "https_proxy") if os.environ.get(key))
    prefix = f"env {proxy_env} " if proxy_env else ""
    if args.action == "setup":
        run("ssh", args.host, f"mkdir -p {base}/scripts")
        run("scp", str(ROOT / "scripts/remote-linux-setup.sh"), f"{args.host}:{base}/scripts/")
        run("ssh", "-t", args.host, f"{prefix}bash {base}/scripts/remote-linux-setup.sh")
        return
    local = ROOT / "target" / "remote-build" / build_id
    local.mkdir(parents=True, exist_ok=True)
    if args.action == "build":
        names = subprocess.check_output(
            ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT
        ).decode("utf-8").split("\0")
        archive = local / "source.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            for name in sorted(set(names)):
                path = PurePosixPath(name)
                if not name or not (name in {"Cargo.toml", "Cargo.lock", "CHANGELOG.md"}
                                    or path.parts[0] in {"apps", "crates", "scripts", "schemas", "examples"}):
                    continue
                source = ROOT / name
                if source.is_file() and not source.is_symlink():
                    tar.add(source, arcname=name, recursive=False)
        # mkdir without -p reserves the ID atomically, before uploading any source.
        run("ssh", args.host, f"mkdir -p {base}/runs && mkdir {base}/runs/{build_id}")
        run("scp", str(archive), f"{args.host}:{base}/runs/{build_id}/source.tar.gz")
        print(f"Build ID: {build_id}; retry fetch with --run-id {build_id}", flush=True)
        run("ssh", args.host,
            f"tar -xzf {base}/runs/{build_id}/source.tar.gz -C {base}/runs/{build_id} "
            f"&& {prefix}bash {base}/runs/{build_id}/scripts/remote-linux-build.sh {build_id}")
    destination = fetch_artifacts(args.host, base, build_id, local)
    print(f"Verified artifacts: {destination}")


if __name__ == "__main__":
    main()
