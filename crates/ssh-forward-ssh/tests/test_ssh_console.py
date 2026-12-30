"""Loopback-only regression for the file manager's SSH console.

python -B crates/ssh-forward-ssh/tests/test_ssh_console.py --desktop EXE --work-dir PROJECT_TEMP
The test server accepts a shell request and a fixed exit message. It never runs commands.
"""
import argparse
import ctypes
from ctypes import wintypes as wt
import json
import logging
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time

import paramiko

from test_jump_forwarding import LOOPBACK, TARGET_ALIAS, SshEndpoint, SshSession, config_for, configure_identity
from test_sftp import revision
from test_sftp_console import Input, Key, connect_console

FLAG = "--ssh-forward-internal-ssh"
READY = b"SSH-fixture-ready"
logging.getLogger("paramiko").setLevel(logging.CRITICAL)


class Login(SshSession):
    def __init__(self, endpoint):
        super().__init__(endpoint)
        self.shell = threading.Event()
        self.pty = False

    def check_channel_request(self, kind, chanid):
        if kind == "session":
            return paramiko.OPEN_SUCCEEDED
        return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    def check_channel_pty_request(self, channel, term, width, height, pixelwidth, pixelheight, modes):
        self.pty = True
        return True

    def check_channel_shell_request(self, channel):
        self.endpoint.logins.append(self.pty)
        self.shell.set()
        return True

    def check_channel_subsystem_request(self, channel, name):
        self.endpoint.subsystems.append(name)
        return False


class ShellEndpoint(SshEndpoint):
    def __init__(self):
        super().__init__("target-user", None, None)
        self.connect_to = (LOOPBACK, self.port)  # config_for constructs a throwaway tunnel.
        self.logins = []
        self.subsystems = []
        self.on_open = None
        self.exit_code = 0

    def serve(self, connection):
        with paramiko.Transport(connection) as server:
            server.add_server_key(self.host_key)
            login = Login(self)
            try:
                server.start_server(server=login)
                channel = server.accept(12)
                if not channel or not login.shell.wait(10):
                    return
                with channel:
                    if self.on_open:
                        self.on_open()
                    channel.settimeout(12)
                    channel.sendall(READY + b"\r\n")
                    request = b""
                    while len(request) < 64 and not request.endswith((b"\r", b"\n")):
                        piece = channel.recv(64)
                        if not piece:
                            return
                        request += piece
                    channel.send_exit_status(self.exit_code if request.strip() == b"exit" else 99)
                    channel.shutdown_write()
                # Keep transport alive until the client consumes the exit status.
                deadline = time.monotonic() + 3
                while server.is_active() and time.monotonic() < deadline:
                    time.sleep(0.02)
            except (OSError, EOFError, paramiko.SSHException):
                return


def interact(child):
    api, (keyboard, screen) = connect_console(child)
    try:
        title = ctypes.create_unicode_buffer(256)
        view = ctypes.create_unicode_buffer(4096)
        used = wt.DWORD()
        end = time.monotonic() + 24
        while time.monotonic() < end:
            assert child.poll() is None, "SSH console closed during login"
            api.GetConsoleTitleW(title, len(title))
            if not api.ReadConsoleOutputCharacterW(screen, view, len(view), 0, ctypes.byref(used)):
                raise ctypes.WinError(ctypes.get_last_error())
            if READY.decode() in view.value:
                break
            time.sleep(0.1)
        else:
            raise AssertionError("no interactive shell received")
        assert "SFTP" not in title.value and "sftp>" not in view.value
        assert title.value.endswith("SSH")
        events = [Input(1, Key(down, 1, ord(ch.upper()), 0, ch, 0))
                  for ch in "exit\r" for down in (True, False)]
        entries = (Input * len(events))(*events)
        assert api.WriteConsoleInputW(keyboard, entries, len(events), ctypes.byref(used))
        assert used.value == len(events)
        assert child.wait(timeout=18) == 0
    finally:
        api.CloseHandle(keyboard)
        api.CloseHandle(screen)
        api.FreeConsole()


def session(exe, directory, config, *, console=False, reject=False, stale=False):
    path = directory / "config.json"
    prefs = directory / "preferences.json"
    keys = directory / "known_hosts"
    raw = json.dumps(config, ensure_ascii=False).encode()
    path.write_bytes(raw)
    argv = [exe, FLAG, path, prefs, config["hosts"][-1]["id"], revision(path, prefs)]
    if stale:
        prefs.write_bytes(b'{"switched":true}')
    env = os.environ.copy()
    for name in ("HOME", "USERPROFILE", "TEMP", "TMP", "TMPDIR", "APPDATA", "LOCALAPPDATA"):
        env[name] = str(directory)
    env.pop("SSH_FORWARD_SFTP_CONSOLE", None)
    before = keys.read_bytes() if keys.exists() else None
    if console:
        env["SSH_FORWARD_SFTP_CONSOLE"] = "1"
        start = subprocess.STARTUPINFO()
        start.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        start.wShowWindow = subprocess.SW_HIDE
        with subprocess.Popen(argv, env=env, cwd=directory, startupinfo=start,
                              creationflags=subprocess.CREATE_NEW_CONSOLE) as child:
            try:
                interact(child)
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=8)
    else:
        result = subprocess.run(argv, cwd=directory, input=b"exit\n", capture_output=True, env=env,
                                timeout=25, creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0)
        if reject:
            assert result.returncode != 0, "refused SSH unexpectedly succeeded"
            assert (keys.read_bytes() if keys.exists() else None) == before
        else:
            if result.returncode != 0 or READY not in result.stdout:
                diagnostic = (result.stdout + result.stderr).decode(errors="replace").lower()
                hints = ("permission denied", "bad permissions", "remote host", "not found",
                         "connection reset", "connection closed", "broken pipe", "load key",
                         "verification failed", "authentication failed", "配置", "指纹", "未正常")
                found = [word for word in hints if word in diagnostic]
                print("SSH categories", found, "exit", result.returncode, "ready", READY in result.stdout)
                raise AssertionError("SSH shell did not finish")
    assert path.read_bytes() == raw
    assert not list(directory.glob(".known_hosts-*")), "temporary host keys left behind"


def exercise(exe, directory, mode, direct):
    with ShellEndpoint() as target:
        address = (TARGET_ALIAS, target.port)
        with SshEndpoint("jump-user", address, (LOOPBACK, target.port)) as jump:
            config = config_for(jump, target, directory, 18080, "password" if mode == "reverse" else mode)
            config["tunnels"] = []
            if mode == "reverse":
                config["hosts"][0]["auth"] = configure_identity(jump, directory / "jump key", "private_key")
            if direct:
                config["hosts"].pop(0)
                config["hosts"][0].pop("jump_host_id")
                config["hosts"][0]["hostname"] = LOOPBACK
            keys = directory / "known_hosts"
            session(exe, directory, config, stale=True, reject=True)
            assert not jump.opened and not target.logins and not keys.exists()
            if mode == "password" and not direct:
                target.on_open = lambda: (directory / "preferences.json").write_bytes(b"{}")
                session(exe, directory, config, reject=True)
                target.on_open = None
                assert len(target.logins) == 1 and not keys.exists()
                target.exit_code = 1
                session(exe, directory, config, reject=True)
                assert len(target.logins) == 2 and not keys.exists()
                target.exit_code = 0
            count = len(target.logins)
            console = os.name == "nt" and mode == "password"
            session(exe, directory, config, console=console)
            assert len(target.logins) == count + 1
            if console:
                assert target.logins[-1], "Windows SSH console did not request a PTY"
            assert (address in jump.opened) == (not direct)
            trust = keys.read_text(encoding="utf-8")
            assert target.host_key.get_base64() in trust
            assert (jump.host_key.get_base64() in trust) == (not direct)
            config["settings"]["host_key_policy"] = "strict"
            session(exe, directory, config)
            for endpoint in ([target] if direct else [jump, target]):
                original = endpoint.host_key
                endpoint.host_key = paramiko.RSAKey.generate(2048)
                try:
                    session(exe, directory, config, reject=True)
                finally:
                    endpoint.host_key = original
            assert len(target.logins) == count + 2 and not target.subsystems
            print("direct" if direct else "A to B", mode, "PTY" if console else "pipe",
                  "SSH login, exit, config and host key checks PASS", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[3]
    exe, work = args.desktop.absolute(), args.work_dir.absolute()
    if not all(path.resolve(strict=True).is_relative_to(root) for path in (exe, work)):
        parser.error("both inputs must be inside the project")
    if os.name == "nt" and FLAG.encode() not in exe.read_bytes():
        parser.error("the desktop executable has no SSH console helper")
    methods = ["password", "mixed", "reverse", "private_key"] if os.name == "nt" else ["private_key"]
    for direct in [True, False]:
        for method in methods:
            if direct and method in ("mixed", "reverse"):
                continue
            with tempfile.TemporaryDirectory(prefix="ssh console ", dir=work) as directory:
                exercise(exe, Path(directory), method, direct)


if __name__ == "__main__":
    main()
