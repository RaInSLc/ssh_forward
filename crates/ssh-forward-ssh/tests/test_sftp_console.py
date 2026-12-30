"""Windows-only smoke test of the dedicated SFTP console (including release GUI EXEs).

Run like test_sftp.py. This opens a hidden, dedicated test console on loopback,
sends commands only to that child and checks a complete binary round trip.
"""
import argparse
import ctypes
from ctypes import wintypes as wt
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from test_jump_forwarding import LOOPBACK, TARGET_ALIAS, SshEndpoint, config_for
from test_sftp import FLAG, PAYLOAD, SftpEndpoint, revision


class Key(ctypes.Structure):
    _fields_ = [
        ("pressed", wt.BOOL), ("repeat", wt.WORD), ("virtual", wt.WORD),
        ("scan", wt.WORD), ("character", wt.WCHAR), ("control", wt.DWORD),
    ]


class Input(ctypes.Structure):
    _fields_ = [("type", wt.WORD), ("key", Key)]


def connect_console(child):
    api = ctypes.WinDLL("kernel32", use_last_error=True)
    api.CreateFileW.restype = wt.HANDLE
    api.CreateFileW.argtypes = (
        wt.LPCWSTR, wt.DWORD, wt.DWORD, wt.LPVOID, wt.DWORD, wt.DWORD, wt.HANDLE,
    )
    api.FreeConsole()
    deadline = time.monotonic() + 15
    while not api.AttachConsole(child.pid):
        if child.poll() is not None:
            raise AssertionError(f"console helper exited early ({child.returncode})")
        if time.monotonic() >= deadline:
            raise AssertionError("console not allocated")
        time.sleep(0.08)
    members = (wt.DWORD * 16)()
    count = api.GetConsoleProcessList(members, len(members))
    assert 2 <= count <= len(members) and child.pid in members[:count]
    handles = []
    for name in ("CONIN$", "CONOUT$"):
        raw = api.CreateFileW(name, 0xC0000000, 3, None, 3, 0, None)
        if raw == wt.HANDLE(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        handles.append(wt.HANDLE(raw))
    return api, handles


def interact(child, folder):
    api, (keyboard, screen) = connect_console(child)
    try:
        title = ctypes.create_unicode_buffer(256)
        text = ctypes.create_unicode_buffer(4096)
        used = wt.DWORD()
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            assert child.poll() is None, "console closed before SFTP prompt"
            api.GetConsoleTitleW(title, len(title))
            if not api.ReadConsoleOutputCharacterW(screen, text, len(text), 0, ctypes.byref(used)):
                raise ctypes.WinError(ctypes.get_last_error())
            if "sftp>" in text.value:
                break
            time.sleep(0.1)
        else:
            raise AssertionError("missing interactive SFTP prompt")
        assert "SFTP" in title.value.upper()
        commands = (
            f'lcd "{folder.as_posix()}"\rpwd\rput payload.bin exchange.bin\r'
            'get exchange.bin result.bin\rbye\r'
        )
        events = []
        for ch in commands:
            keycode = ord(ch.upper()) if ch.isalnum() or ch in "\r " else 0
            for down in (True, False):
                events.append(Input(1, Key(down, 1, keycode, 0, ch, 0)))
        entries = (Input * len(events))(*events)
        assert api.WriteConsoleInputW(keyboard, entries, len(events), ctypes.byref(used))
        assert used.value == len(events)
        assert child.wait(timeout=18) == 0
    finally:
        api.CloseHandle(keyboard)
        api.CloseHandle(screen)
        api.FreeConsole()


def exercise(exe, folder):
    path = folder / "config.json"
    prefs = folder / "preferences.json"
    (folder / "payload.bin").write_bytes(PAYLOAD)
    with SftpEndpoint(folder / "remote.bin") as target:
        address = (TARGET_ALIAS, target.port)
        with SshEndpoint("jump-user", address, (LOOPBACK, target.port)) as jump:
            config = config_for(jump, target, folder, 18080, "password")
            config["tunnels"] = []
            path.write_text(json.dumps(config), encoding="utf-8")
            env = os.environ.copy()
            for name in ("HOME", "USERPROFILE", "TMP", "TEMP", "TMPDIR", "APPDATA", "LOCALAPPDATA"):
                env[name] = str(folder)
            env["SSH_FORWARD_SFTP_CONSOLE"] = "1"
            startup = subprocess.STARTUPINFO()
            startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
            startup.wShowWindow = subprocess.SW_HIDE
            argv = [exe, FLAG, path, prefs, config["hosts"][-1]["id"], revision(path, prefs)]
            with subprocess.Popen(
                argv, cwd=folder, env=env, creationflags=subprocess.CREATE_NEW_CONSOLE,
                startupinfo=startup,
            ) as child:
                try:
                    interact(child, folder)
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.wait(timeout=6)
            assert target.sessions == 1 and address in jump.opened
            assert (folder / "result.bin").read_bytes() == PAYLOAD
            assert (folder / "remote.bin").read_bytes() == PAYLOAD
            assert (folder / "known_hosts").exists()
            print("Windows dedicated console: SFTP prompt, put, get, bye and trust commit passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("Windows required")
    root = Path(__file__).resolve().parents[3]
    exe = args.desktop.absolute()
    work = args.work_dir.absolute()
    if not all(p.resolve(strict=True).is_relative_to(root) for p in (exe, work)):
        parser.error("both inputs must be inside the project")
    if os.name == "nt" and FLAG.encode() not in exe.read_bytes():
        parser.error("this desktop executable has no internal SFTP helper")
    with tempfile.TemporaryDirectory(prefix="sftp console ", dir=work) as folder:
        exercise(exe, Path(folder))


if __name__ == "__main__":
    main()
