"""Exercise remote and dynamic forwarding modes against the SSH fixture.

Run with Paramiko installed and a built ssh-forward CLI:
  python -B crates/ssh-forward-ssh/tests/test_modes_forwarding.py --cli PATH --work-dir PROJECT_TEMP
"""
import argparse
import http.client
import json
import socket
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_jump_forwarding import (  # noqa: E402
    BODY,
    LOOPBACK,
    TARGET_ALIAS,
    SshEndpoint,
    config_for,
    running_cli,
)


@contextmanager
def http_service(body):
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, _format, *_args):
            pass

    with ThreadingHTTPServer((LOOPBACK, 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield (LOOPBACK, server.server_port)
        finally:
            server.shutdown()
            thread.join(timeout=3)


@contextmanager
def endpoints(service_address):
    with SshEndpoint("target-user", service_address, service_address) as target:
        with SshEndpoint(
            "jump-user", (TARGET_ALIAS, target.port), (LOOPBACK, target.port)
        ) as jump:
            yield jump, target


def free_port():
    with socket.create_server((LOOPBACK, 0)) as unused:
        return unused.getsockname()[1]


def fetch_reverse_http(process, address):
    deadline = time.monotonic() + 12
    last_error = None
    while time.monotonic() < deadline:
        if process.poll() is not None:
            _, errors = process.communicate()
            raise AssertionError(errors.decode(errors="replace"))
        connection = http.client.HTTPConnection(address[0], address[1], timeout=1)
        try:
            connection.request("GET", "/")
            response = connection.getresponse()
            return response.status, response.read()
        except (OSError, http.client.HTTPException) as error:
            last_error = error
            time.sleep(0.1)
        finally:
            connection.close()
    raise AssertionError(f"no HTTP response through reverse forward: {last_error}")


def recv_exact(sock, size):
    data = bytearray()
    while len(data) < size:
        chunk = sock.recv(size - len(data))
        if not chunk:
            raise EOFError("SOCKS5 connection closed")
        data.extend(chunk)
    return bytes(data)


def socks5_http_get(process, proxy_address, destination):
    deadline = time.monotonic() + 12
    last_error = None
    while time.monotonic() < deadline:
        if process.poll() is not None:
            _, errors = process.communicate()
            raise AssertionError(errors.decode(errors="replace"))
        try:
            with socket.create_connection(proxy_address, timeout=2) as sock:
                sock.sendall(b"\x05\x01\x00")
                assert recv_exact(sock, 2) == b"\x05\x00"
                request = (
                    b"\x05\x01\x00\x01"
                    + socket.inet_aton(destination[0])
                    + destination[1].to_bytes(2, "big")
                )
                sock.sendall(request)
                reply = recv_exact(sock, 4)
                assert reply[:2] == b"\x05\x00", f"SOCKS5 CONNECT failed: {reply!r}"
                if reply[3] == 1:
                    recv_exact(sock, 6)
                elif reply[3] == 3:
                    recv_exact(sock, recv_exact(sock, 1)[0] + 2)
                elif reply[3] == 4:
                    recv_exact(sock, 18)
                else:
                    raise AssertionError(f"unknown SOCKS5 address type: {reply[3]}")
                sock.sendall(
                    b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
                )
                chunks = []
                while True:
                    chunk = sock.recv(4096)
                    if not chunk:
                        break
                    chunks.append(chunk)
                response = b"".join(chunks)
                head, separator, body = response.partition(b"\r\n\r\n")
                assert separator, response
                status = int(head.split(b"\r\n", 1)[0].split()[1])
                return status, body
        except (OSError, EOFError) as error:
            last_error = error
            time.sleep(0.1)
    raise AssertionError(f"no HTTP response through SOCKS5 forward: {last_error}")


def test_remote_forward_returns_local_http_body(cli, work):
    body = b"reverse forwarded local HTTP response body"
    with http_service(body) as local_address:
        with endpoints(local_address) as (jump, target):
            reverse_port = free_port()
            target.reverse_address = (LOOPBACK, reverse_port)
            try:
                with tempfile.TemporaryDirectory(
                    prefix="ssh remote ", dir=work
                ) as folder:
                    directory = Path(folder)
                    config = config_for(
                        jump, target, directory, local_address[1], "private_key"
                    )
                    tunnel = config["tunnels"][0]
                    tunnel.update(
                        type="remote",
                        remote={"host": LOOPBACK, "port": reverse_port},
                    )
                    path = directory / "config.json"
                    path.write_text(json.dumps(config), encoding="utf-8")
                    with running_cli(cli, path) as process:
                        status, received = fetch_reverse_http(
                            process, (LOOPBACK, reverse_port)
                        )
                    assert status == 200 and received == body
            finally:
                target.reverse_address = None


def test_dynamic_socks5_forward_fetches_http_body(cli, work):
    with http_service(BODY) as service_address:
        with endpoints(service_address) as (jump, target):
            with tempfile.TemporaryDirectory(prefix="ssh dynamic ", dir=work) as folder:
                directory = Path(folder)
                local_port = free_port()
                config = config_for(
                    jump, target, directory, local_port, "private_key"
                )
                tunnel = config["tunnels"][0]
                tunnel["type"] = "dynamic"
                tunnel.pop("remote", None)
                path = directory / "config.json"
                path.write_text(json.dumps(config), encoding="utf-8")
                with running_cli(cli, path) as process:
                    status, received = socks5_http_get(
                        process, (LOOPBACK, local_port), service_address
                    )
                assert status == 200 and received == BODY


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[3]
    cli = args.cli.resolve(strict=True)
    work = args.work_dir.resolve(strict=True)
    if not cli.is_relative_to(root) or not work.is_relative_to(root):
        parser.error("the executable and fixture work directory must both be inside the project")
    test_remote_forward_returns_local_http_body(cli, work)
    print("remote forward returned the local HTTP body")
    test_dynamic_socks5_forward_fetches_http_body(cli, work)
    print("dynamic SOCKS5 forward fetched the remote HTTP body")


if __name__ == "__main__":
    main()
