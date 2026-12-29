#!/usr/bin/env python3
"""A bundled connector reaches only the hosts it declares (Issue #1921, #1505).

    python3 scripts/provider-egress/check.py [NAME ...]     # default: gmo-fx gmo-coin
    python3 scripts/provider-egress/check.py --selftest     # the sandbox itself catches a call to an undeclared host

Each connector is started with test keys in a network namespace of its own (Linux, `unshare -n -m`) that has
no way out: a loopback, a name server that answers every name with one made-up address and logs the name,
and a listener that takes every outgoing TCP connection and logs where it was meant to go (the original
address and port, and the server name of a TLS hello). Nothing leaves this machine, no real counterpart is
reached, and no real key or data is used. The connector is driven over its stdio with the read-only requests
of its `spec` (hello, market.history, market.snapshot, subscribe, account reads); it never gets an order.

What was asked for must be in EXPECTED below: the hosts decided for each connector (the same ones as in the
table of destinations in docs/legal/privacy.md, which is checked here too, and in the declaration's `hosts`
when it has them). A name outside them, or a connection by an address instead of a name, is a failure. The
list is written here, not read from the connector's source, so that changing the host a connector calls
is a change somebody has to make in this file as well, and review (a list read from the source would follow
the source and never differ).

Exit code (the same as scripts/supply-chain.mjs): 0 only when every connector was checked and passed; 1 when
something was found (a name outside EXPECTED, a connection by address); 2 when something could not be checked
(no target: not Linux or a tool is missing, no source in this tree, the sandbox did not start, the connector asked
for nothing so nothing was seen) and nothing was found. "Could not check" is never 0, so it cannot read as a pass.

What this does NOT show (written here, in docs/spec/verification.md and on the Issue):
  * Only requests that were made. The fake counterpart has no certificate a connector trusts, so each path
    stops at its first connection: a host asked only later on a path (after a reply that cannot come here)
    is not seen. The requests below are the first of every request a connector's spec lists.
  * A host decided at run time from data (a redirect, a value in a reply) is not seen, for the same reason.
  * Linux only (`unshare`, `ip`, `iptables`). On another OS or without them the check says "対象なし" (exit 2).
  * It looks at a connector's own process tree, not at the QRP program (which has its own list: privacy.md).
"""

import json
import os
import platform
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
FAKE_ADDRESS = "198.51.100.1"  # TEST-NET-2: what every name is answered with
REDIRECT_PORT = 9443
DEFAULT = ["gmo-fx", "gmo-coin"]
# The hosts decided for each bundled connector (privacy.md: "利用者のプロバイダーの先"). Change with a decision.
EXPECTED = {
    "gmo-fx": {"forex-api.coin.z.com"},
    "gmo-coin": {"api.coin.z.com"},
}
# Test values only (with spaces, so that no secret scan reads them as keys): nothing is sent anywhere.
TEST_KEYS = {"api_key": "test key, not a real one", "api_secret": "test secret, not a real one"}


# ---------------------------------------------------------------- inside the sandbox

class Sandbox:
    def __init__(self):
        self.log = []
        self.lock = threading.Lock()

    def note(self, kind, **fields):
        with self.lock:
            self.log.append(dict(kind=kind, **fields))

    def dns(self):
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.bind(("127.0.0.1", 53))
        while True:
            data, peer = sock.recvfrom(512)
            i, labels = 12, []
            while data[i]:
                n = data[i]
                labels.append(data[i + 1:i + 1 + n].decode("ascii", "replace"))
                i += n + 1
            qtype = struct.unpack("!H", data[i + 1:i + 3])[0]
            self.note("dns", name=".".join(labels).lower(), qtype=qtype)
            question = data[12:i + 5]
            answers = b"\x00\x01" if qtype == 1 else b"\x00\x00"
            reply = data[:2] + b"\x81\x80\x00\x01" + answers + b"\x00\x00\x00\x00" + question
            if qtype == 1:
                reply += b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x3c\x00\x04" + socket.inet_aton(FAKE_ADDRESS)
            sock.sendto(reply, peer)

    @staticmethod
    def server_name(hello):
        """The server name of a TLS ClientHello, or None."""
        try:
            i = 43
            i += 1 + hello[i]
            i += 2 + struct.unpack("!H", hello[i:i + 2])[0]
            i += 1 + hello[i]
            end = i + 2 + struct.unpack("!H", hello[i:i + 2])[0]
            i += 2
            while i < end:
                kind, length = struct.unpack("!HH", hello[i:i + 4])
                if kind == 0:
                    return hello[i + 9:i + 4 + length].decode("ascii", "replace").lower()
                i += 4 + length
        except (IndexError, struct.error):
            pass
        return None

    def tcp(self):
        server = socket.socket()
        server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        server.bind(("127.0.0.1", REDIRECT_PORT))
        server.listen(64)

        def one(conn):
            try:
                original = conn.getsockopt(socket.SOL_IP, 80, 16)  # SO_ORIGINAL_DST
                port = struct.unpack("!H", original[2:4])[0]
                address = socket.inet_ntoa(original[4:8])
                conn.settimeout(2)
                try:
                    hello = conn.recv(4096)
                except OSError:
                    hello = b""
                name = self.server_name(hello) if hello[:1] == b"\x16" else None
                self.note("tcp", to=address, port=port, server_name=name, tls=hello[:1] == b"\x16")
            except OSError as error:
                self.note("error", message=str(error))
            finally:
                conn.close()

        while True:
            conn, _ = server.accept()
            threading.Thread(target=one, args=(conn,), daemon=True).start()

    def start(self):
        def sh(*args):
            subprocess.run(args, check=True)
        sh("mount", "--make-rprivate", "/")
        resolv = "/tmp/egress-resolv.conf"
        with open(resolv, "w") as out:
            out.write("nameserver 127.0.0.1\n")
        sh("mount", "--bind", resolv, "/etc/resolv.conf")
        sh("ip", "link", "set", "lo", "up")
        sh("ip", "route", "add", "local", "0.0.0.0/0", "dev", "lo")
        sh("iptables", "-t", "nat", "-A", "OUTPUT", "-p", "tcp", "!", "-d", "127.0.0.1",
           "-j", "REDIRECT", "--to-ports", str(REDIRECT_PORT))
        for target in (self.dns, self.tcp):
            threading.Thread(target=target, daemon=True).start()
        time.sleep(0.3)


class Driver:
    """The connector over its stdio: the read-only requests of its spec."""

    def __init__(self, command):
        env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": "/tmp/egress-home"}
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=subprocess.DEVNULL, text=True, env=env)
        self.number = 0

    def call(self, method, params=None):
        self.number += 1
        self.process.stdin.write(json.dumps({"id": self.number, "method": method, "params": params or {}}) + "\n")
        self.process.stdin.flush()
        while True:
            line = self.process.stdout.readline()
            if not line:
                return {}
            message = json.loads(line)
            if message.get("id") == self.number:
                return message

    def close(self):
        try:
            self.call("shutdown")
        except (OSError, ValueError):
            pass
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()


def drive(command):
    """Every read the connector's spec lists, once. Never an order."""
    driver = Driver(command)
    driver.call("hello", {"protocol": {"min": "0.2", "max": "0.2"}, "stage": 1, "secrets": TEST_KEYS})
    spec = driver.call("spec").get("result", {})
    for market in spec.get("markets", {}).values():
        for dataset in market.get("market.history", {}).get("datasets", []):
            for symbol in dataset.get("symbols", [])[:1]:
                driver.call("market.history", {"dataset": dataset["id"], "symbol": symbol, "granularity": "MIN1",
                                               "from": "2024-03-01T00:00:00Z", "to": "2024-03-01T01:00:00Z"})
        if "market.snapshot" in market:
            driver.call("market.snapshot", {})
        if "market.subscribe" in market:
            symbols = [s for d in market.get("market.history", {}).get("datasets", []) for s in d.get("symbols", [])][:1]
            for kind in market["market.subscribe"].get("kinds", {}):
                driver.call("subscribe", {"topics": [{"topic": f"market.{kind}", "keys": symbols}]})
    time.sleep(1.5)  # a stream connects in the background
    for method in ("accounts.list", "account.balance", "account.positions", "orders.list", "fills.list"):
        if method in spec.get("features", {}) or method in ("accounts.list",):
            driver.call(method, {})
    driver.close()


def selftest_traffic():
    """Calls that are not declared anywhere: the sandbox must see both."""
    for target in (("undeclared-host.example", 443), ("203.0.113.9", 443)):
        try:
            sock = socket.create_connection(target, timeout=2)
            sock.close()
        except OSError:
            pass


def inside(argv):
    mode, out = argv[0], argv[1]
    sandbox = Sandbox()
    sandbox.start()
    if mode == "selftest":
        selftest_traffic()
    else:
        drive(argv[2:])
    time.sleep(0.5)
    with open(out, "w") as file:
        json.dump(sandbox.log, file)


# ---------------------------------------------------------------- outside

def unsupported():
    if platform.system() != "Linux":
        return f"{platform.system()} には network namespace が無い(Linux だけ)"
    for tool in ("unshare", "ip", "iptables"):
        if not shutil.which(tool):
            return f"{tool} が無い(unshare・ip〔iproute2〕・iptables が要る)"
    return None


def isolated(args):
    """`unshare -n -m` as root; as a user, `-r` as well (a user namespace; may be refused by the OS)."""
    prefix = ["unshare", "-n", "-m"] if os.geteuid() == 0 else ["unshare", "-r", "-n", "-m"]
    return prefix + args


def run_inside(mode, name_args, log_path):
    command = isolated([sys.executable, os.path.abspath(__file__), "--inside", mode, log_path] + name_args)
    done = subprocess.run(command, capture_output=True, text=True, timeout=300)
    if done.returncode != 0 or not os.path.exists(log_path):
        raise RuntimeError(f"the sandbox did not start (exit {done.returncode}): {done.stderr.strip()[-400:]}")
    with open(log_path) as file:
        return json.load(file)


def declared_hosts(name):
    """The hosts decided for `name`; the document and the declaration have to agree with them."""
    expected = EXPECTED.get(name)
    if expected is None:
        raise RuntimeError(f"{name}: no decided hosts in EXPECTED (add them, with the decision, to scripts/provider-egress/check.py)")
    with open(os.path.join(ROOT, "docs", "legal", "privacy.md"), encoding="utf-8") as file:
        privacy = file.read().lower()
    for host in sorted(expected):
        if not re.search(r"(?<![a-z0-9.-])" + re.escape(host) + r"(?![a-z0-9-])", privacy):
            raise RuntimeError(f"{name}: {host} is not in docs/legal/privacy.md")
    with open(os.path.join(ROOT, "examples", f"provider-{name}", "provider.json"), encoding="utf-8") as file:
        declared = json.load(file).get("hosts")
    if declared is not None and not set(declared) <= expected:
        raise RuntimeError(f"{name}: provider.json hosts {sorted(declared)} has a host outside the decided {sorted(expected)}")
    return expected


def problems_of(log, allowed):
    problems = []
    asked = sorted({e["name"] for e in log if e["kind"] == "dns"} |
                   {e["server_name"] for e in log if e["kind"] == "tcp" and e.get("server_name")})
    for name in asked:
        if name not in allowed:
            problems.append(f"{name} へ通信しようとした(決めた宛先 EXPECTED にない)")
    for entry in log:
        if entry["kind"] == "tcp" and entry["to"] != FAKE_ADDRESS:
            problems.append(f"名前でなく {entry['to']}:{entry['port']} へ直接つなごうとした")
        if entry["kind"] == "error":
            problems.append(f"見張りの内側のエラー: {entry['message']}")
    return asked, problems


def binary_of(name):
    directory = os.path.join(ROOT, "examples", f"provider-{name}")
    if not os.path.exists(os.path.join(directory, "Cargo.toml")):
        return directory, None
    binary = os.path.join(directory, "target", "release", f"qrp-provider-{name}")
    # Always asked: a build that is up to date does nothing, and a stale binary would be checked for the old source.
    subprocess.run(["cargo", "build", "--release", "--locked", "--manifest-path",
                    os.path.join(directory, "Cargo.toml")], check=True, stdout=sys.stderr)
    return directory, binary


UNABLE = 2  # could not be checked (supply-chain.mjs: STALE / UNABLE)
FOUND = 1


def main(argv):
    if argv and argv[0] == "--inside":
        return inside(argv[1:])
    reason = unsupported()
    if reason:
        print(f"provider-egress: 対象なし({reason}) — 検査していない(終了コード {UNABLE}、合格ではない)")
        return UNABLE
    import tempfile
    work = tempfile.mkdtemp(prefix="provider-egress-")
    if argv == ["--selftest"]:
        try:
            log = run_inside("selftest", [], os.path.join(work, "selftest.json"))
        except (RuntimeError, subprocess.TimeoutExpired) as error:
            print(f"provider-egress: selftest UNABLE: {error}")
            return UNABLE
        asked, problems = problems_of(log, set())
        caught_name = any("undeclared-host.example" in p for p in problems)
        caught_address = any("直接つなごう" in p for p in problems)
        if not (caught_name and caught_address):
            print(f"provider-egress: selftest FAILED: the sandbox did not see both calls (saw {asked}; {problems})")
            return FOUND
        print("provider-egress: selftest ok (a call to an undeclared name and one by address were both seen)")
        return 0
    found = unable = False
    for name in argv or DEFAULT:
        directory, binary = binary_of(name)
        if binary is None:
            print(f"provider-egress: {name}: 対象なし(この木に examples/provider-{name}/Cargo.toml が無い。検査していない)")
            unable = True
            continue
        try:
            log = run_inside("drive", [binary], os.path.join(work, f"{name}.json"))
            allowed = declared_hosts(name)
        except (RuntimeError, subprocess.TimeoutExpired) as error:
            print(f"provider-egress: {name}: UNABLE: {error}")
            unable = True
            continue
        asked, problems = problems_of(log, allowed)
        if not asked and not problems:
            print(f"provider-egress: {name}: UNABLE: どこにも通信しようとしなかった(駆動が届いていない。何も確かめていない)")
            unable = True
            continue
        print(f"provider-egress: {name}: {'FAIL' if problems else 'ok'} asked={asked} declared={sorted(allowed)}")
        for problem in problems:
            print(f"  {problem}")
        found = found or bool(problems)
    # A finding wins over "could not check", as in supply-chain.mjs.
    return FOUND if found else UNABLE if unable else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
