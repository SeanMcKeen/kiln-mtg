"""Run Cargo through a temporary crates.io-only CONNECT proxy using explicit DNS.

For hosts whose system resolver is unavailable although direct DNS/network work.
TLS stays end-to-end between Cargo and crates.io. No system settings are edited.
Usage: python3 -I tools/network/cargo-resolver.py --dns 192.168.222.2 -- cargo fetch ...
"""
import argparse
import ipaddress
import os
import select
import socket
import socketserver
import subprocess
import threading

ALLOWED = {"index.crates.io", "static.crates.io", "crates.io", "registry.npmjs.org"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dns", required=True, type=ipaddress.ip_address)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command
    if command and command[0] == "--":
        command = command[1:]
    if not command or command[0] not in {"cargo", "npm"}:
        parser.error("provide a cargo or npm command after --")
    cache = {}
    lock = threading.Lock()

    def addresses(host):
        with lock:
            if host not in cache:
                result = subprocess.run(
                    ["dig", "@" + str(args.dns), host, "A", "+short", "+time=3", "+tries=1"],
                    capture_output=True, text=True, timeout=5, check=True)
                found = []
                for line in result.stdout.splitlines():
                    try:
                        address = ipaddress.ip_address(line.strip())
                    except ValueError:
                        continue
                    if address.version == 4:
                        found.append(str(address))
                if not found:
                    raise OSError("explicit DNS returned no IPv4 address for " + host)
                cache[host] = found
            return list(cache[host])

    class Handler(socketserver.BaseRequestHandler):
        def handle(self):
            upstream = None
            try:
                self.request.settimeout(15)
                header = bytearray()
                while b"\r\n\r\n" not in header:
                    data = self.request.recv(4096)
                    if not data or len(header) + len(data) > 16384:
                        return
                    header.extend(data)
                first = bytes(header).split(b"\r\n", 1)[0].decode("ascii")
                method, target, _ = first.split()
                host, port = target.rsplit(":", 1)
                if method != "CONNECT" or host not in ALLOWED or port != "443":
                    self.request.sendall(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                    return
                for address in addresses(host):
                    try:
                        upstream = socket.create_connection((address, 443), timeout=10)
                        break
                    except OSError:
                        continue
                if upstream is None:
                    raise OSError("cannot connect to " + host)
                self.request.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                tail = bytes(header).split(b"\r\n\r\n", 1)[1]
                if tail:
                    upstream.sendall(tail)
                upstream.settimeout(30)
                while True:
                    ready, _, _ = select.select([self.request, upstream], [], [], 120)
                    if not ready:
                        return
                    for source in ready:
                        data = source.recv(65536)
                        if not data:
                            return
                        destination = upstream if source is self.request else self.request
                        destination.sendall(data)
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                # No request headers, environment credentials, or TLS bytes.
                print("cargo resolver:", str(error), flush=True)
            finally:
                if upstream is not None:
                    upstream.close()

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True
        allow_reuse_address = False

    with Server(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        environment = dict(os.environ)
        environment["CARGO_HTTP_PROXY"] = f"http://127.0.0.1:{server.server_address[1]}"
        if command[0] == "npm":
            environment["NPM_CONFIG_PROXY"] = environment["CARGO_HTTP_PROXY"]
            environment["NPM_CONFIG_HTTPS_PROXY"] = environment["CARGO_HTTP_PROXY"]
            environment["NPM_CONFIG_NOPROXY"] = ""
            environment["NPM_CONFIG_STRICT_SSL"] = "true"
        # The workaround is restricted to the child Cargo process and this
        # allowlisted proxy; Cargo's original certificate checks stay enabled.
        try:
            result = subprocess.run(command, env=environment)
        finally:
            server.shutdown()
            thread.join(timeout=5)
        raise SystemExit(result.returncode)


if __name__ == "__main__":
    main()
