"""Runs a provider as a child and writes down, one line each, the method of every request the client
sends it (nothing else: no params, no values). The provider is not changed and does not know.

usage: tee.py <log file> <command word> ...
"""
import json
import subprocess
import sys
import threading

log_path, command = sys.argv[1], sys.argv[2:]
child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE)


def forward_out():
    for line in child.stdout:
        sys.stdout.buffer.write(line)
        sys.stdout.buffer.flush()


out = threading.Thread(target=forward_out, daemon=True)
out.start()
with open(log_path, "ab", buffering=0) as log:
    for line in sys.stdin.buffer:
        try:
            method = json.loads(line.decode("utf-8")).get("method", "")
        except Exception:
            method = "?"
        log.write((method + "\n").encode("utf-8"))
        try:
            child.stdin.write(line)
            child.stdin.flush()
        except Exception:
            break
try:
    child.stdin.close()
except Exception:
    pass
try:
    child.wait(timeout=3)
except Exception:
    child.kill()
out.join(timeout=1)
