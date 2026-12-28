"""Exercise the released SSH command path against two isolated SSH endpoints.

Run with Paramiko installed and a built ssh-forward CLI:
  python -B crates/ssh-forward-ssh/tests/test_jump_forwarding.py --cli PATH --work-dir PROJECT_TEMP
"""
import argparse
import base64
import ctypes
import http.client
import json
import os
import secrets
import select
import shutil
import signal
import socket
import subprocess
import tempfile
import threading
import time
import uuid
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import paramiko


LOOPBACK = "127.0.0.1"
TARGET_ALIAS = "b.jump-fixture.invalid"
BODY = b"service reached through SSH A and B"


class Service(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", str(len(BODY)))
        self.end_headers()
        self.wfile.write(BODY)

    def log_message(self, _format, *_args):
        pass


class SshSession(paramiko.ServerInterface):
    def __init__(self, endpoint):
        self.endpoint = endpoint
        self.channels = {}
        self.reverse_listener = None
        self.transport = None

    def get_allowed_auths(self, _username):
        return "password" if self.endpoint.password else "publickey"

    def check_auth_publickey(self, username, key):
        if username == self.endpoint.username and key == self.endpoint.key:
            return paramiko.AUTH_SUCCESSFUL
        return paramiko.AUTH_FAILED

    def check_auth_password(self, username, password):
        if username == self.endpoint.username and password == self.endpoint.password:
            return paramiko.AUTH_SUCCESSFUL
        return paramiko.AUTH_FAILED

    def check_channel_direct_tcpip_request(self, channel_id, _origin, destination):
        if destination != self.endpoint.allowed:
            return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED
        self.channels[channel_id] = self.endpoint.connect_to
        self.endpoint.opened.append(destination)
        return paramiko.OPEN_SUCCEEDED


    def check_port_forward_request(self, address, port):
        if (address, port) != self.endpoint.reverse_address:
            return False
        time.sleep(1.8)
        listener = socket.create_server((address, port))
        listener.settimeout(0.2)
        self.reverse_listener = listener
        threading.Thread(target=self.accept_forwarded, daemon=True).start()
        return port

    def accept_forwarded(self):
        while not self.endpoint.done.is_set() and self.reverse_listener is not None:
            try:
                connection, origin = self.reverse_listener.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            threading.Thread(
                target=self.forward_connection,
                args=(connection, origin),
                daemon=True,
            ).start()

    def forward_connection(self, connection, origin):
        try:
            with connection:
                channel = self.transport.open_forwarded_tcpip_channel(
                    origin, self.endpoint.reverse_address
                )
                with channel:
                    pipe(channel, connection)
        except (EOFError, OSError, paramiko.SSHException):
            return

    def close(self):
        if self.reverse_listener is not None:
            self.reverse_listener.close()


class SshEndpoint:
    def __init__(self, username, allowed, connect_to):
        self.username = username
        self.allowed = allowed
        self.connect_to = connect_to
        self.host_key = paramiko.RSAKey.generate(2048)
        self.key = None
        self.password = None
        self.opened = []
        self.reverse_address = None
        self.done = threading.Event()
        self.listener = socket.create_server((LOOPBACK, 0))
        self.listener.settimeout(0.2)
        self.port = self.listener.getsockname()[1]
        self.acceptor = threading.Thread(target=self.accept, daemon=True)

    def __enter__(self):
        self.acceptor.start()
        return self

    def __exit__(self, *_args):
        self.done.set()
        self.acceptor.join(timeout=3)
        self.listener.close()

    def accept(self):
        while not self.done.is_set():
            try:
                connection, _ = self.listener.accept()
            except socket.timeout:
                continue
            threading.Thread(target=self.serve, args=(connection,), daemon=True).start()

    def serve(self, connection):
        with paramiko.Transport(connection) as transport:
            transport.add_server_key(self.host_key)
            server = SshSession(self)
            server.transport = transport
            try:
                transport.start_server(server=server)
                while transport.is_active() and not self.done.is_set():
                    channel = transport.accept(0.2)
                    if channel is not None:
                        threading.Thread(
                            target=relay,
                            args=(channel, server.channels.pop(channel.get_id())),
                            daemon=True,
                        ).start()
            except (EOFError, OSError, paramiko.SSHException):
                return
            finally:
                server.close()


def relay(channel, target):
    with channel:
        try:
            with socket.create_connection(target, timeout=5) as upstream:
                pipe(channel, upstream)
        except (EOFError, OSError, paramiko.SSHException):
            return


def pipe(channel, upstream):
    try:
        while True:
            inputs, _, _ = select.select([channel, upstream], [], [], 5)
            if not inputs:
                if channel.closed:
                    break
                continue
            for source in inputs:
                chunk = source.recv(65536)
                if not chunk:
                    return
                destination = upstream if source is channel else channel
                destination.sendall(chunk)
    except (EOFError, OSError, paramiko.SSHException):
        return


def windows_credential(password):
    class Blob(ctypes.Structure):
        _fields_ = [("size", ctypes.c_uint32), ("data", ctypes.c_void_p)]

    plaintext = password.encode()
    buffer = ctypes.create_string_buffer(plaintext)
    source = Blob(len(plaintext), ctypes.addressof(buffer))
    protected = Blob()
    crypt32 = ctypes.WinDLL("crypt32", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.LocalFree.argtypes = [ctypes.c_void_p]
    kernel32.LocalFree.restype = ctypes.c_void_p
    if not crypt32.CryptProtectData(
        ctypes.byref(source), None, None, None, None, 1, ctypes.byref(protected)
    ):
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        return base64.b64encode(ctypes.string_at(protected.data, protected.size)).decode()
    finally:
        kernel32.LocalFree(protected.data)


def restrict_windows_key(key_path):
    # The development workspace may be on SMB, where the file owner is the
    # authenticated share account rather than the local desktop account.
    script = r"""
$ErrorActionPreference = 'Stop'
$key = $env:SSH_FORWARD_FIXTURE_KEY_PATH
$acl = Get-Acl -LiteralPath $key
$acl.SetAccessRuleProtection($true, $true)
$acl.PurgeAccessRules([Security.Principal.SecurityIdentifier]::new('S-1-3-4'))
Set-Acl -LiteralPath $key -AclObject $acl
$acl = Get-Acl -LiteralPath $key
$owner = $acl.GetOwner([Security.Principal.SecurityIdentifier])
$acl.SetAccessRuleProtection($true, $true)
$rules = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
foreach ($id in @($rules | ForEach-Object IdentityReference | Select-Object -Unique)) {
    if ($id -ne $owner -and $id.Value -notin @('S-1-5-18', 'S-1-5-32-544')) {
        $acl.PurgeAccessRules($id)
    }
}
Set-Acl -LiteralPath $key -AclObject $acl
"""
    environment = {name: value for name, value in os.environ.items()
                   if name.upper() != "PSMODULEPATH"}
    environment["SSH_FORWARD_FIXTURE_KEY_PATH"] = str(key_path)
    subprocess.run(
        [shutil.which("pwsh.exe") or "powershell.exe",
         "-NoProfile", "-NonInteractive", "-Command", script],
        env=environment,
        check=True,
    )


def configure_identity(endpoint, key_path, auth_mode):
    if auth_mode == "password":
        endpoint.key = None
        endpoint.password = secrets.token_urlsafe(24)
        return {"type": "password", "encrypted_password": windows_credential(endpoint.password)}
    endpoint.password = None
    endpoint.key = paramiko.RSAKey.generate(2048)
    endpoint.key.write_private_key_file(str(key_path))
    if os.name == "nt":
        restrict_windows_key(key_path)
    return {"type": "private_key", "private_key": str(key_path)}


def config_for(jump, target, directory, local_port, mode):
    hosts = []
    for name, endpoint, hostname in [("A", jump, LOOPBACK), ("B", target, TARGET_ALIAS)]:
        auth_mode = ("password" if name == "A" else "private_key") if mode == "mixed" else mode
        hosts.append({
            "id": str(uuid.uuid4()),
            "name": name,
            "hostname": hostname,
            "port": endpoint.port,
            "username": endpoint.username,
            "auth": configure_identity(endpoint, directory / f"{name} private key", auth_mode),
        })
    hosts[1]["jump_host_id"] = hosts[0]["id"]
    tunnel = {
        "id": str(uuid.uuid4()), "name": "jump-test", "host_id": hosts[1]["id"], "type": "local",
        "local": {"host": LOOPBACK, "port": local_port},
        "remote": {"host": LOOPBACK, "port": target.connect_to[1]},
    }
    return {"version": 2, "settings": {"connect_timeout_seconds": 4}, "hosts": hosts, "tunnels": [tunnel]}


@contextmanager
def running_cli(cli, config_path):
    process = subprocess.Popen(
        [cli, "--config", config_path, "start", "jump-test"],
        cwd=config_path.parent,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    try:
        yield process
    finally:
        if process.poll() is None:
            if os.name == "nt":
                process.terminate()
            else:
                process.send_signal(signal.SIGINT)
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                process.kill()
        process.communicate(timeout=8)


def http_through_tunnel(process, port):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        if process.poll() is not None:
            _, errors = process.communicate()
            raise AssertionError(errors.decode(errors="replace"))
        connection = http.client.HTTPConnection(LOOPBACK, port, timeout=1)
        try:
            connection.request("GET", "/")
            response = connection.getresponse()
            assert response.status == 200 and response.read() == BODY
            return
        except (OSError, http.client.RemoteDisconnected):
            time.sleep(0.1)
        finally:
            connection.close()
    raise AssertionError("no HTTP response through the A-to-B tunnel")


def expect_rejection(cli, path, message):
    with running_cli(cli, path) as process:
        out, errors = process.communicate(timeout=12)
        details = errors.decode(errors="replace")
        assert process.returncode and message in details, (out.decode(errors="replace"), details)


def exercise_reverse(cli, path, config, target):
    with socket.create_server((LOOPBACK, 0)) as unused:
        port = unused.getsockname()[1]
    tunnel = config["tunnels"][0]
    tunnel.update(id=str(uuid.uuid4()), type="remote", remote={"host": LOOPBACK, "port": port})
    path.write_text(json.dumps(config), encoding="utf-8")
    # Match ssh_forward_core::runtime::config_path_tag (low 32 bits of FNV-1a).
    tag = 0xCBF29CE484222325
    for byte in path.name.encode("utf-8"):
        tag = ((tag ^ byte) * 0x100000001B3) & 0xFFFFFFFF
    log = path.parent / "logs" / f"cfg-{tag:08x}-tunnel-{tunnel['id']}.log"
    target.reverse_address = (LOOPBACK, port)
    try:
        with running_cli(cli, path) as process:
            started_at = time.monotonic()
            while time.monotonic() - started_at < 10:
                if process.poll() is not None:
                    _, errors = process.communicate()
                    raise AssertionError(errors.decode(errors="replace"))
                if log.exists() and "remote forward success for:" in log.read_text(encoding="utf-8"):
                    assert time.monotonic() - started_at >= 1.7
                    with socket.create_connection(target.reverse_address, timeout=2):
                        break
                time.sleep(0.05)
            else:
                raise AssertionError("no OpenSSH confirmation for the delayed reverse listener")
    finally:
        target.reverse_address = None
    expect_rejection(cli, path, "remote port forwarding failed")


def exercise(cli, directory, jump, target, mode):
    with socket.create_server((LOOPBACK, 0)) as unused:
        port = unused.getsockname()[1]
    config = config_for(jump, target, directory, port, mode)
    path = directory / "config.json"
    known_hosts = directory / "known_hosts"

    def save():
        path.write_text(json.dumps(config), encoding="utf-8")

    save()
    with running_cli(cli, path) as process:
        http_through_tunnel(process, port)
    assert jump.allowed in jump.opened and target.allowed in target.opened

    records = known_hosts.read_text(encoding="utf-8")
    for address, endpoint in [(LOOPBACK, jump), (TARGET_ALIAS, target)]:
        assert f"[{address}]:{endpoint.port} " in records
        assert endpoint.host_key.get_base64() in records

    config["settings"]["host_key_policy"] = "strict"
    save()
    with running_cli(cli, path) as process:
        http_through_tunnel(process, port)

    for label, endpoint in [("A", jump), ("B", target)]:
        original = endpoint.host_key
        endpoint.host_key = paramiko.RSAKey.generate(2048)
        try:
            expect_rejection(cli, path, "HOST IDENTIFICATION HAS CHANGED")
        finally:
            endpoint.host_key = original
        assert known_hosts.read_text(encoding="utf-8") == records
        print(f"{mode}: strict policy rejected changed key for {label}")

    for host in config["hosts"]:
        auth = host["auth"]
        wrong = (
            {"type": "password", "encrypted_password": windows_credential(secrets.token_urlsafe(24))}
            if auth["type"] == "password" else
            {"type": "private_key", "private_key": str(directory / "missing key")}
        )
        host["auth"] = wrong
        save()
        expect_rejection(cli, path, "Permission denied")
        host["auth"] = auth
        save()

    print(f"{mode}: independent credentials, per-hop host keys and HTTP forwarding verified")
    exercise_reverse(cli, path, config, target)
    print(f"{mode}: delayed reverse bind acknowledgement and explicit bind rejection verified")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    parser.add_argument("--auth", choices=("private_key", "password", "mixed"))
    args = parser.parse_args()
    if args.auth in {"password", "mixed"} and os.name != "nt":
        parser.error("DPAPI password fixtures require Windows")
    root = Path(__file__).resolve().parents[3]
    cli = args.cli.resolve(strict=True)
    work = args.work_dir.resolve(strict=True)
    if not cli.is_relative_to(root) or not work.is_relative_to(root):
        parser.error("the executable and fixture work directory must both be inside the project")

    with ThreadingHTTPServer((LOOPBACK, 0), Service) as service:
        server = threading.Thread(target=service.serve_forever, daemon=True)
        server.start()
        try:
            service_address = (LOOPBACK, service.server_port)
            with SshEndpoint("target-user", service_address, service_address) as target:
                with SshEndpoint("jump-user", (TARGET_ALIAS, target.port), (LOOPBACK, target.port)) as jump:
                    modes = ("password", "private_key", "mixed") if os.name == "nt" else ("private_key",)
                    if args.auth:
                        modes = (args.auth,)
                    for mode in modes:
                        with tempfile.TemporaryDirectory(prefix="ssh jump ", dir=work) as folder:
                            exercise(cli, Path(folder), jump, target, mode)
        finally:
            service.shutdown()
            server.join(timeout=3)


if __name__ == "__main__":
    main()
