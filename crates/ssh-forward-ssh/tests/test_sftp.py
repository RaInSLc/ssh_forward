"""Exercise the desktop SFTP child with real OpenSSH, on loopback only.

python -B crates/ssh-forward-ssh/tests/test_sftp.py --desktop EXE --work-dir PROJECT_TEMP
Requires Paramiko and both system OpenSSH clients. No remote hosts are used.
"""
import argparse
import hashlib
import json
import os
import secrets
import stat
import subprocess
import tempfile
from pathlib import Path

import paramiko

from test_jump_forwarding import (
    LOOPBACK, TARGET_ALIAS, SshEndpoint, SshSession, config_for, configure_identity, windows_credential,
)

PAYLOAD = bytes(range(256)) * 2049 + b"\x00\r\n\x1a\xff"
FLAG = "--ssh-forward-internal-sftp"


class Files(paramiko.SFTPServerInterface):
    """Expose only the fixture's single data file, never any other path."""

    def __init__(self, server, endpoint):
        super().__init__(server)
        self.endpoint = endpoint
        self.endpoint.sessions += 1
        if self.endpoint.on_open:
            self.endpoint.on_open()

    def stat(self, path):
        info = paramiko.SFTPAttributes()
        if path in ("", ".", "/"):
            info.st_mode = stat.S_IFDIR | 0o755
            return info
        if path in ("/exchange.bin", "exchange.bin") and self.endpoint.file.exists():
            return paramiko.SFTPAttributes.from_stat(self.endpoint.file.stat())
        return paramiko.SFTP_NO_SUCH_FILE

    lstat = stat

    def open(self, path, flags, _attr):
        if path not in ("/exchange.bin", "exchange.bin"):
            return paramiko.SFTP_PERMISSION_DENIED
        handle = paramiko.SFTPHandle(flags)
        if flags & (os.O_WRONLY | os.O_RDWR):
            handle.writefile = self.endpoint.file.open("wb")
        elif self.endpoint.file.is_file():
            handle.readfile = self.endpoint.file.open("rb")
        else:
            return paramiko.SFTP_NO_SUCH_FILE
        return handle


class TargetSession(SshSession):
    def check_channel_request(self, kind, chanid):
        if kind == "session":
            return paramiko.OPEN_SUCCEEDED
        return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    def check_channel_subsystem_request(self, channel, name):
        if not self.endpoint.available or name != "sftp":
            return False
        return super().check_channel_subsystem_request(channel, name)


class SftpEndpoint(SshEndpoint):
    def __init__(self, file):
        super().__init__("target-user", None, (LOOPBACK, 80))
        self.file = file
        self.sessions = 0
        self.on_open = None
        self.available = True

    def serve(self, connection):
        with paramiko.Transport(connection) as transport:
            transport.add_server_key(self.host_key)
            transport.set_subsystem_handler("sftp", paramiko.SFTPServer, Files, self)
            keep = []
            try:
                transport.start_server(server=TargetSession(self))
                while transport.is_active() and not self.done.is_set():
                    channel = transport.accept(0.2)
                    if channel is not None:
                        keep.append(channel)
            except (EOFError, OSError, paramiko.SSHException):
                return


def revision(path, prefs):
    digest = hashlib.sha256()
    for file in (path, prefs):
        if file.exists():
            digest.update(hashlib.sha256(file.read_bytes()).digest())
    return digest.hexdigest()


def session(exe, folder, config, should_pass, expected="", stale=False, simulate_switch=False):
    path = folder / "config.json"
    prefs = folder / "preferences.json"
    data = json.dumps(config, ensure_ascii=False).encode()
    path.write_bytes(data)
    signature = revision(path, prefs)
    if stale:
        prefs.write_bytes(b"{}")
    argv = [str(exe), FLAG, str(path), str(prefs), config["hosts"][-1]["id"], signature]
    environment = os.environ.copy()
    environment.pop("SSH_FORWARD_SFTP_CONSOLE", None)
    for name in ("HOME", "USERPROFILE", "TMP", "TEMP", "TMPDIR", "APPDATA", "LOCALAPPDATA"):
        environment[name] = str(folder)
    commands = (
        f'lcd "{folder.as_posix()}"\npwd\nput payload.bin exchange.bin\n'
        'get exchange.bin result.bin\nbye\n'
    ).encode()
    if simulate_switch:
        commands = b"pwd\nbye\n"
    before = (folder / "known_hosts").read_bytes() if (folder / "known_hosts").exists() else None
    result = folder / "result.bin"
    if result.exists():
        result.unlink()
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    with subprocess.Popen(
        argv, cwd=folder, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, creationflags=flags, env=environment,
    ) as process:
        try:
            out, err = process.communicate(commands, timeout=25)
        except subprocess.TimeoutExpired:
            process.kill()
            process.communicate(timeout=5)
            raise AssertionError("SFTP client did not exit in time") from None
    diagnostic = (out + err).decode(errors="replace")
    for host in config["hosts"]:
        secret = host["auth"].get("encrypted_password")
        if secret:
            assert secret not in diagnostic and secret not in " ".join(argv)
    assert path.read_bytes() == data
    assert not list(folder.glob(".known_hosts-*")), "unreleased temporary trust record"
    if should_pass:
        if process.returncode != 0 or not result.exists():
            # Only show diagnostic categories. Do not print the raw command or credentials.
            hints = ["Permission denied", "not found", "Bad configuration", "unknown option",
                     "usage:", "Host key verification", "could not", "Invalid", "No such file",
                     "Connection closed", "Connected to", "配置", "失败", "SFTP", "无法"]
            print("observed categories", [h for h in hints if h.lower() in diagnostic.lower()])
            raise AssertionError(f"no completed download (exit {process.returncode})")
        assert result.read_bytes() == PAYLOAD
        assert (folder / "remote.bin").read_bytes() == PAYLOAD
        assert "Remote working directory" in diagnostic
    else:
        assert process.returncode != 0, "failed SFTP unexpectedly succeeded"
        assert not result.exists()
        current = (folder / "known_hosts").read_bytes() if (folder / "known_hosts").exists() else None
        assert current == before, "failed session changed trust"
        if expected:
            assert expected.lower() in diagnostic.lower(), f"missing diagnostic {expected}"


def exercise(exe, folder, mode, direct):
    (folder / "payload.bin").write_bytes(PAYLOAD)
    with SftpEndpoint(folder / "remote.bin") as target:
        address = (TARGET_ALIAS, target.port)
        with SshEndpoint("jump-user", address, (LOOPBACK, target.port)) as jump:
            identity = "password" if mode == "key_to_password" else mode
            config = config_for(jump, target, folder, 18080, identity)
            if mode == "key_to_password":
                config["hosts"][0]["auth"] = configure_identity(jump, folder / "A key", "private_key")
            config["tunnels"] = []
            hosts = config["hosts"]
            if direct:
                hosts.pop(0)
                hosts[0].pop("jump_host_id")
                hosts[0]["hostname"] = LOOPBACK
            session(exe, folder, config, False, "配置", stale=True)
            assert not jump.opened and not target.sessions
            target.available = False
            session(exe, folder, config, False, "subsystem request failed")
            target.available = True
            assert not (folder / "known_hosts").exists()
            if mode == "password" and not direct:
                target.on_open = lambda: (folder / "preferences.json").write_bytes(b'{"changed":true}')
                session(exe, folder, config, False, "未写入", simulate_switch=True)
                target.on_open = None
                assert target.sessions == 1 and not (folder / "known_hosts").exists()
                print("changed selection during SFTP: no trust commit")
            before = target.sessions
            session(exe, folder, config, True)
            assert target.sessions == before + 1
            assert (address in jump.opened) == (not direct)
            trusted = (folder / "known_hosts").read_text(encoding="utf-8")
            assert target.host_key.get_base64() in trusted
            assert (jump.host_key.get_base64() in trusted) == (not direct)
            config["settings"]["host_key_policy"] = "strict"
            session(exe, folder, config, True)
            assert target.sessions == before + 2
            for endpoint in ([target] if direct else [jump, target]):
                original = endpoint.host_key
                endpoint.host_key = paramiko.RSAKey.generate(2048)
                try:
                    session(exe, folder, config, False, "IDENTIFICATION HAS CHANGED")
                finally:
                    endpoint.host_key = original
            for host in hosts:
                auth = host["auth"]
                if auth["type"] == "password":
                    host["auth"] = {
                        "type": "password",
                        "encrypted_password": windows_credential(secrets.token_urlsafe(18)),
                    }
                else:
                    host["auth"] = {"type": "private_key", "private_key": str(folder / "missing key")}
                try:
                    session(exe, folder, config, False, "Permission denied")
                finally:
                    host["auth"] = auth
            assert target.sessions == before + 2
            label = "direct" if direct else "A to B"
            print(f"{label} {mode}: put/get {len(PAYLOAD)} bytes, strict trust and refusals passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[3]
    exe = args.desktop.absolute()
    work = args.work_dir.absolute()
    if not all(p.resolve(strict=True).is_relative_to(root) for p in (exe, work)):
        parser.error("both inputs must be inside the project")
    if os.name == "nt" and FLAG.encode() not in exe.read_bytes():
        parser.error("this desktop executable has no internal SFTP helper")
    modes = ["password", "mixed", "key_to_password", "private_key"] if os.name == "nt" else ["private_key"]
    for direct in [True, False]:
        for mode in modes:
            if direct and mode in ("mixed", "key_to_password"):
                continue
            with tempfile.TemporaryDirectory(prefix="sftp fixture ", dir=work) as folder:
                exercise(exe, Path(folder), mode, direct)


if __name__ == "__main__":
    main()
