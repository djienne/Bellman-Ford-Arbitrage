"""Run the paper bot on the Tokyo VPS (next to XEMM) and bring its recordings home.

  python vps.py deploy IMAGE     # upload the binary of a built image (name a fixed tag such as
                                 # bellman-hyperliquid:model12) and config.toml, (re)start bellman-paper
  python vps.py status           # unit, memory, disk, the newest minute summary
  python vps.py logs [N]         # last N journal lines (default 50)
  python vps.py pull [--dry-run] # copy closed recordings to runs-tokyo/, verify, delete the VPS's
                                 # finished runs, keep the local copy under LOCAL_CAP_BYTES
  python vps.py live build       # build the live-feature image and upload its binary (no credentials)
  python vps.py live creds       # upload HYPERLIQUID_KEYS/bellman_ford.env (mode 600); refuses XEMM's key
  python vps.py live check       # read-only: balances, open orders, fee, routes
  python vps.py live reconcile --session ID     # read-only
  python vps.py live validate|cleanup|run ...   # REAL ORDERS: needs --allow-real-orders and the
                                                # user's go for that session
  python vps.py live start --allow-real-orders  # REAL ORDERS, non-stop: installs and starts the
                                                # bellman-live service; it takes bellman-paper's place
  python vps.py live stop | live resume         # sell and stop | clear a halt and start again
  python vps.py live status | live logs         # money, halt, unit; its journal

Nothing is compiled on the VPS: its one CPU carries a live XEMM bot. The binary comes out of the
image built and tested on this PC (it needs glibc <= 2.34; the VPS has 2.35, checked 2026-12-05).
The paper unit has no credentials and no HL_PUBLIC_WS, so it connects to Hyperliquid directly and
records raw frames: its runs replay without any archive.

Hyperliquid limits one IP to 10 WebSocket connections, 1000 subscriptions and 30 new connections
a minute. XEMM's seven units hold 7 of the 10 on its server (counted from its code, 2026-12-05),
and a dropped socket may still count while its replacement connects. The paper unit adds 1 (8 of
10): the user accepted that on 2026-12-05. Real orders take the paper unit's place (user,
2026-12-25), never a ninth connection: the two units conflict, and `live` refuses while the paper
unit runs. Never use this key from the PC while bellman-live runs: the lock is per host. Hyperliquid's API has no IPv6
address, so the server's IPv6 does not help. DOCS/VALIDATION.md.

Disk: the VPS has ~9 GB free and XEMM's collectors stop below 4 GB. The uploaded config caps the
recordings at VPS_CAP_BYTES (the bot stops itself there and deletes nothing). The cap is a running
total that only a restart recomputes, from everything under runs/, so a run carries the bytes of
the run before it for its whole life: `pull` can only delete a run after it has finished. The unit
therefore restarts itself cleanly every day (RuntimeMaxSec): at 0.48 GB a day (measured
2026-12-05) a run's total peaks near 1.5 GB of the 3 GiB, where 3-day runs would hit the cap in
their third day.
With no pull for about 3 days (this PC off) the finished runs add up to the cap and the bot blocks
itself: it writes runs/RECORDING_LIMIT_REACHED and waits. The next `pull` copies and deletes the
finished runs, removes that marker and restarts the unit, which continues the same paper accounts.
"""
import hashlib
import io
import json
import re
import shlex
import subprocess
import sys
import tarfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
# The address stays out of git: freqtrade/VPS/vps.env holds TOKYO_HOST=user@ip (shared with check.py).
ENV = dict(l.split("=", 1) for l in (ROOT.parent / "VPS" / "vps.env").read_text().split() if "=" in l)
# BELLMAN_HOST: this bot's own server or address, once it has one. TOKYO_HOST is XEMM's server.
HOST = ENV.get("BELLMAN_HOST") or ENV["TOKYO_HOST"]
KEY = Path(ENV.get("BELLMAN_KEY") or ENV.get("TOKYO_KEY") or Path.home() / ".ssh" / "id_rsa")
REMOTE = "/root/bellman"
# Real-order sessions get their own directory: live.rs reads SOURCE_SHA256 and config.toml from the
# working directory and writes runs/live there, and the paper unit may run a different build.
LIVE_REMOTE = "/root/bellman-live"
UNIT_NAME = "bellman-paper"
# Change EPOCH whenever a TOKYO_* value below changes: the bot refuses to start a known epoch on
# another timing profile.
EPOCH = "tokyo-measured-2026-12"
# The Tokyo accounts use timing measured on this server, not the built-in 100/250/500 ms grid
# (DOCS/VALIDATION.md, 2026-12-05). All in ms.
# Arrival, in the bot's receipt-time frame: an order is matched 526 ms after it is sent (p10 473,
# p90 601: 76 real Hyperliquid IOCs of the live XEMM bot on this server, 2026-11-11 to 12-05;
# 15 spot IOCs from the PC on 2026-09-30 agree once its longer route is taken off), and the book
# that shows a block reaches this server 175 (bbo) to 199 (l2Book) ms after it. 526 + 187 = 713;
# the accounts bracket that by 50 ms.
TOKYO_ARRIVAL_MS = [650, 700, 750]
# Confirmation: send -> fill evidence in hand, the same 76 orders, tail included (XEMM waits on a
# REST fills listing that can lag by seconds; this bot also has the account stream, so the tail
# may overstate). The engine needs every value above the slowest arrival, so `config` lifts the
# 35 values under 751 to 751; the median, 757, is unchanged.
TOKYO_CONFIRMATION_MS = [
    704, 1032, 759, 867, 722, 844, 664, 670, 705, 723, 757, 801, 821, 874, 1135, 829, 705, 726, 1581,
    688, 1523, 2632, 719, 957, 749, 663, 648, 1042, 747, 712, 755, 735, 655, 687, 629, 784, 970, 660,
    846, 683, 20135, 675, 823, 817, 1030, 666, 828, 3231, 773, 797, 854, 733, 764, 1022, 741, 801, 1064,
    698, 742, 756, 1099, 719, 719, 701, 786, 717, 696, 806, 790, 744, 803, 749, 689, 755, 764, 8199,
]
# Account check before an entry: openOrders, userFillsByTime and spotClearinghouseState in
# sequence on one kept-alive connection, timed from this server on 2026-12-05 (an empty account).
TOKYO_ENTRY_CHECK_MS = [38, 33, 34, 35, 39, 38, 39, 41]
VPS_CAP_BYTES = 3 * 2**30
LOCAL = ROOT / "runs-tokyo"
# ~0.5 GB/day expected (October's direct-feed runs): about two months. Oldest runs go first.
LOCAL_CAP_BYTES = 30e9
XEMM_CREDS = ROOT.parent / "XEMM" / "CROSS_EXCHANGE_MARKET_MAKING_LIGHTER_ASTER" / "LIGHTER_ASTER_BOT" / "hyperliquid.env"
LIVE_CREDS = ROOT.parent / "HYPERLIQUID_KEYS" / "bellman_ford.env"
LIVE_UNIT = "bellman-live"
LIVE_ARGS = "--routes all --amount-usdc 50 --loss-usdc 5"  # Per loop; per UTC day (user, 2026-12-25).

# Below every XEMM unit: its timing is real money. Reusing the epoch ID restores the accounts.
UNIT = f"""[Unit]
Description=Bellman-Ford Hyperliquid spot screener, paper accounts (no credentials)
After=network-online.target
Wants=network-online.target
# A bot that dies at start must not open a connection every 30 s on the live XEMM bot's address.
StartLimitIntervalSec=600
StartLimitBurst=5

[Service]
WorkingDirectory={REMOTE}
ExecStart={REMOTE}/bellman-arb run --new-paper-epoch {EPOCH}
Restart=always
RestartSec=30
TimeoutStopSec=30
RuntimeMaxSec=1d
MemoryMax=256M
Nice=10
CPUWeight=20

[Install]
WantedBy=multi-user.target
"""

# Every session ends at midnight UTC, or with an error after selling what it held; the next start
# first finishes an interrupted one. It never gives up while inventory may be held (one connection a
# minute at most), except on exit 3: halt.json says why, and a person has to look.
LIVE_SERVICE = f"""[Unit]
Description=Bellman-Ford Hyperliquid spot arbitrage, REAL ORDERS
After=network-online.target
Wants=network-online.target
Conflicts={UNIT_NAME}.service
StartLimitIntervalSec=0

[Service]
WorkingDirectory={LIVE_REMOTE}
ExecStart={LIVE_REMOTE}/bellman-arb live serve --credentials {LIVE_REMOTE}/hyperliquid.env --allow-real-orders {LIVE_ARGS}
Restart=always
RestartSec=60
RestartPreventExitStatus=3
TimeoutStopSec=300
MemoryMax=256M
Nice=10
CPUWeight=20

[Install]
WantedBy=multi-user.target
"""

LIVE_STATUS = r'''
import json, os, subprocess, time
def sh(c): return subprocess.run(c, shell=True, capture_output=True, text=True).stdout.strip()
root = "/root/bellman-live/runs/live"
show = lambda p: sh(f"systemctl show bellman-live -p {p} --value")
print("unit:", show("ActiveState"), "| since", show("ActiveEnterTimestamp"), "| restarts:", show("NRestarts"), "| paper unit:", sh("systemctl is-active bellman-paper"))
if os.path.exists(root + "/halt.json"): print("HALTED:", open(root + "/halt.json").read().strip())
try:
    s = json.load(open(root + "/status.json"))
    print("summary age s:", int(time.time() - s.pop("utc_ms") / 1000), "|", ", ".join(f"{k} {v}" for k, v in s.items()))
except OSError as e: print("no summary yet:", e)
'''

STATUS = r'''
import json, os, shutil, subprocess, time
def sh(c): return subprocess.run(c, shell=True, capture_output=True, text=True).stdout.strip()
root = "/root/bellman/runs"
mem = sh("systemctl show bellman-paper -p MemoryCurrent --value")
print("unit:", sh("systemctl is-active bellman-paper"), "| since", sh("systemctl show bellman-paper -p ActiveEnterTimestamp --value"),
      "| memory MB:", int(mem) // 2**20 if mem.isdigit() else mem, "| restarts:", sh("systemctl show bellman-paper -p NRestarts --value"))
used = sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(root) for f in fs)
print("disk free GB: %.1f | runs/ GB: %.2f | load: %s" % (shutil.disk_usage("/").free / 1e9, used / 1e9, sh("cut -d' ' -f1-3 /proc/loadavg")))
for flag in ("RECORDING_LIMIT_REACHED", "blocked.json"):
    if os.path.exists(os.path.join(root, flag)): print("FLAG:", flag, open(os.path.join(root, flag)).read()[:200])
try:
    run = json.load(open(os.path.join(root, "current.json")))
    path = os.path.join(root, run, "status.json")
    s = json.load(open(path))
    print(run, "| summary age s:", int(time.time() - os.path.getmtime(path)), "| model", s.get("model_version"), "| epoch", s.get("paper_epoch"),
          "| books", s.get("accepted_books"), "| connections", s.get("connections"), "| markets", s.get("markets_subscribed"),
          "| invalid", s.get("invalid"), "| recorded GB: %.2f" % (s.get("recording_total_bytes", 0) / 1e9))
    for a in s["accounts"]:
        print("  %4s ms  USDC %s  completed %s  failed %s  paused %s" % (a["latency_ms"], a["balances"]["0"], a["completed"], a["failed"], a["paused"]))
except Exception as e:
    print("no summary yet:", e)
'''

# A dead route fails in ~1 min instead of hanging; stalls of tens of seconds are ridden out.
OPTS = ["-i", str(KEY), "-o", "IdentitiesOnly=yes", "-o", "BatchMode=yes", "-o", "ConnectTimeout=30",
        "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=4"]
# Seconds for one command or file; minutes are normal. On 2026-12-23 an ssh.exe of XEMM's pull never
# exited after its command had finished, and Windows ended that whole pull 3 h later.
HANG_S = 900


def ssh(cmd, stdin=None, capture=False):
    return subprocess.run(["ssh", *OPTS, HOST, cmd], input=stdin, check=True, capture_output=capture, text=capture,
                          timeout=HANG_S)


def binary(image):
    """The release binary and its source hashes, out of a locally built image."""
    out = ROOT / "tmp" / "vps"
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run(["docker", "rm", "-f", "bellman-extract"], capture_output=True)
    subprocess.run(["docker", "create", "--name", "bellman-extract", image], check=True, capture_output=True)
    try:
        for src in ("/usr/local/bin/bellman-arb", "/app/SOURCE_SHA256"):
            subprocess.run(["docker", "cp", f"bellman-extract:{src}", str(out / Path(src).name)], check=True, capture_output=True)
    finally:
        subprocess.run(["docker", "rm", "bellman-extract"], capture_output=True)
    return (out / "bellman-arb").read_bytes(), (out / "SOURCE_SHA256").read_bytes()


def upload(files, dest=REMOTE):
    """files: {name: (bytes, mode)}, extracted into dest."""
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as tar:
        for name, (data, mode) in files.items():
            info = tarfile.TarInfo(name)
            info.size, info.mode, info.mtime = len(data), mode, int(time.time())
            tar.addfile(info, io.BytesIO(data))
    ssh(f"umask 077 && mkdir -p {dest}/runs && tar -x --no-same-owner -C {dest}", stdin=buf.getvalue())


def starts(dest=REMOTE):
    """The uploaded binary loads on this host (wrong glibc fails here), then replaces the old one."""
    ssh(f"cd {dest} && timeout 20 ./bellman-arb.new help 2>&1 | grep -q 'commands:' && mv bellman-arb.new bellman-arb")


def own_address():
    """Real orders fail closed: no ninth Hyperliquid connection on the address the live XEMM bot uses."""
    if ssh(f"systemctl is-active {UNIT_NAME} || true", capture=True).stdout.strip() != "inactive":
        sys.exit(f"refused: {UNIT_NAME} runs here and XEMM holds 7 of Hyperliquid's 10 connections per IP; stop it first")
    if ssh(f"systemctl is-active {LIVE_UNIT} || true", capture=True).stdout.strip() == "active":
        sys.exit(f"refused: {LIVE_UNIT} is trading; `live stop` first")


def config():
    """config.toml as the paper unit runs it: the smaller recording cap and the measured Tokyo timing."""
    text, n = re.subn(r"(?m)^record_limit_bytes\s*=.*$", f"record_limit_bytes = {VPS_CAP_BYTES}", (ROOT / "config.toml").read_text())
    text, m = re.subn(r"(?m)^latency_ms\s*=.*$", f"latency_ms = {TOKYO_ARRIVAL_MS} # arrival only, measured (vps.py)", text)
    assert n == 1 and m == 1, "config.toml: record_limit_bytes or latency_ms not found"
    floor = max(TOKYO_ARRIVAL_MS) + 1
    return "\n".join([text.rstrip(), "", "[local_timing]", 'session = "tokyo-xemm-hl-ioc-20261111-20261205"',
                      f"confirmation_ms = {[max(v, floor) for v in TOKYO_CONFIRMATION_MS]}",
                      f"entry_check_ms = {TOKYO_ENTRY_CHECK_MS}", "surviving_depth_pct = 100", ""])


def deploy(image):
    # Enabled counts too: a halted or restarting live unit still owns the connection and the key.
    if ssh(f"systemctl is-enabled {LIVE_UNIT} 2>/dev/null || true", capture=True).stdout.strip() == "enabled":
        sys.exit(f"refused: {LIVE_UNIT} is installed for real orders and the paper unit would stop it; `live stop` first")
    exe, hashes = binary(image)
    upload({"bellman-arb.new": (exe, 0o755), "SOURCE_SHA256": (hashes, 0o644), "config.toml": (config().encode(), 0o644)})
    starts()
    ssh(f"cat > /etc/systemd/system/{UNIT_NAME}.service <<'EOF'\n{UNIT}EOF\n"
        f"systemctl daemon-reload && systemctl enable -q {UNIT_NAME} && systemctl restart {UNIT_NAME}"
        f" && sleep 5 && systemctl --no-pager status {UNIT_NAME} | head -6")


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def pull(dry_run, live=False):
    """Copies every closed file not here yet (a finished run's files, and the current run's
    compressed segments), checks its SHA-256 against the VPS's, then deletes the VPS's finished
    runs that are complete here. File by file at ~2 MB/s, like XEMM's pull."""
    print(time.strftime("%Y-%m-%d %H:%M:%SZ", time.gmtime()), "pull", "live" if live else "paper", "--dry-run" if dry_run else "", flush=True)
    runs = f"{LIVE_REMOTE}/runs/live" if live else f"{REMOTE}/runs"
    home = LOCAL / "live" if live else LOCAL
    listing = ssh(f"cd {runs} && cat current.json && echo && find . -path ./live -prune -o -type f -printf '%s %P\\n'", capture=True).stdout.splitlines()
    current = json.loads(listing[0]).split("/")[-1]
    sizes = {rel: int(size) for size, rel in (l.split(" ", 1) for l in listing[1:] if l)}
    sizes = {rel: s for rel, s in sizes.items() if re.match(r"[\w-]+/(market/(run-\d+/)?)?[\w.-]+$" if live else r"run-\d+/[\w.-]+$", rel)}
    closed = sorted(rel for rel in sizes if not rel.startswith(current + "/") or rel.endswith(".jsonl.zst"))
    home.mkdir(parents=True, exist_ok=True)
    manifest_path = home / "pulled.json"
    manifest = json.loads(manifest_path.read_text()) if manifest_path.exists() else {}
    todo = [rel for rel in closed if manifest.get(rel, {}).get("size") != sizes[rel]]
    remote = {}
    for i in range(0, 0 if dry_run else len(todo), 200):
        out = ssh(f"cd {runs} && nice sha256sum " + " ".join(shlex.quote(r) for r in todo[i:i + 200]), capture=True).stdout
        remote.update({rel: digest for digest, rel in (l.split("  ", 1) for l in out.splitlines())})
    copied = failed = 0
    for rel in todo:
        if dry_run:
            print(f"  would copy {rel} ({sizes[rel] / 1e6:.1f} MB)")
            continue
        local = home / rel
        local.parent.mkdir(parents=True, exist_ok=True)
        part = local.with_name(local.name + ".part")
        # A relative target: scp would read a drive letter (C:) as a host name.
        try:
            copied_ok = subprocess.run(["scp", "-q", "-l", "16000", *OPTS, f"{HOST}:{runs}/{rel}", part.name],
                                       cwd=part.parent, timeout=HANG_S).returncode == 0
        except subprocess.TimeoutExpired:
            copied_ok = False
        if not copied_ok or sha256(part) != remote[rel]:
            part.unlink(missing_ok=True)
            failed += 1
            print(f"  FAILED {rel}: copy or checksum; the next pull retries it")
            continue
        part.replace(local)
        copied += 1
        manifest[rel] = {"size": sizes[rel], "sha256": remote[rel]}
        manifest_path.write_text(json.dumps(manifest, indent=1, sort_keys=True))
    here = lambda rel: manifest.get(rel, {}).get("size") == sizes[rel] and (home / rel).is_file() and (home / rel).stat().st_size == sizes[rel]
    finished = sorted({rel.split("/")[0] for rel in sizes} - {current})
    done = [run for run in finished if all(here(rel) for rel in sizes if rel.startswith(run + "/"))]
    for run in done:
        print(f"  {'would delete' if dry_run else 'delete'} VPS {run}")
    if done and not dry_run:
        ssh(f"cd {runs} && rm -rf -- " + " ".join(done))
    print(f"  {len(sizes)} files on the VPS, {len(closed)} closed, {len(todo)} to copy"
          f"{'' if dry_run else f' ({copied} copied, {failed} failed)'}, {len(done)} finished runs complete here", flush=True)
    # Only runs the VPS no longer has: one it still holds would be copied again. Of real sessions
    # only the market tape goes, never the order records.
    local_runs = sorted(p for p in home.glob("*/market" if live else "run-*") if p.is_dir())
    size = {p: sum(f.stat().st_size for f in p.rglob("*") if f.is_file()) for p in local_runs}
    total = sum(size.values())
    for p in local_runs:
        if total <= LOCAL_CAP_BYTES:
            break
        run = p.relative_to(home).parts[0]
        if run == current or (run in finished and run not in done):
            continue
        print(f"  {'would delete' if dry_run else 'delete'} local {p.relative_to(home)} ({size[p] / 1e6:.0f} MB)")
        if not dry_run:
            for f in sorted(p.rglob("*"), reverse=True):
                f.unlink() if f.is_file() else f.rmdir()
            p.rmdir()
        total -= size[p]
    print(f"  local copy: {total / 1e9:.2f} GB (cap {LOCAL_CAP_BYTES / 1e9:.0f} GB)", flush=True)
    if not dry_run and not live:
        # The bot blocked itself at its cap: the finished runs are home and gone, so let it record again.
        ssh(f"cd {runs} && if [ -e RECORDING_LIMIT_REACHED ]; then rm -f RECORDING_LIMIT_REACHED blocked.json"
            f" && systemctl reset-failed {UNIT_NAME}; systemctl restart {UNIT_NAME} && echo '  the bot was blocked at its recording cap: restarted'; fi;"
            " echo \"  VPS: $(df -m --output=avail / | tail -1 | tr -d ' ') MB free\"")


def fields(path):
    return {k.strip(): v.strip().strip("'\"").lower() for k, v in
            (l.split("=", 1) for l in path.read_text().splitlines() if "=" in l and not l.lstrip().startswith("#"))}


def live(args):
    """Real-order sessions run as a transient unit, output to the journal: a dropped ssh
    connection must not kill a session that holds inventory (the binary does not handle SIGHUP, and a
    closed stdout would panic it)."""
    action, rest = (args[0] if args else "status"), args[1:]
    creds = f"--credentials {LIVE_REMOTE}/hyperliquid.env"
    if action in ("validate", "cleanup", "run", "start", "resume"):
        own_address()
    if action in ("start", "resume"):
        if action == "start" and "--allow-real-orders" not in rest:
            sys.exit("real orders: pass --allow-real-orders, with the user's go")
        ssh((f"cat > /etc/systemd/system/{LIVE_UNIT}.service <<'EOF'\n{LIVE_SERVICE}EOF\nsystemctl daemon-reload && systemctl disable -q {UNIT_NAME}; "
             if action == "start" else f"rm -f {LIVE_REMOTE}/runs/live/halt.json; ")
            + f"systemctl reset-failed {LIVE_UNIT} 2>/dev/null; systemctl enable -q {LIVE_UNIT} && systemctl start {LIVE_UNIT} && sleep 20")
        ssh("python3 -", stdin=LIVE_STATUS.encode())
    elif action == "stop":
        ssh(f"systemctl disable -q {LIVE_UNIT}; systemctl stop {LIVE_UNIT}; journalctl -u {LIVE_UNIT} --no-pager -n 5 -o cat")
    elif action == "status":
        ssh("python3 -", stdin=LIVE_STATUS.encode())
    elif action == "build":
        # Its own tag: `docker compose build` would put the live build under :local.
        subprocess.run(["docker", "build", "--build-arg", "FEATURES=live", "-t", "bellman-hyperliquid:live", str(ROOT)], check=True)
        exe, hashes = binary("bellman-hyperliquid:live")
        upload({"bellman-arb.new": (exe, 0o755), "SOURCE_SHA256": (hashes, 0o644),
                "config.toml": (re.sub(r"(?m)^record_limit_bytes\s*=.*$", f"record_limit_bytes = {VPS_CAP_BYTES}",
                                       (ROOT / "config.toml").read_text()).encode(), 0o644)}, LIVE_REMOTE)
        starts(LIVE_REMOTE)
        ssh(f"ls -l {LIVE_REMOTE}")
    elif action == "creds":
        # XEMM's live bot trades with its key on this very VPS, and Hyperliquid numbers orders
        # per key: a session sharing it would collide with real money. Fail closed.
        new, xemm = fields(LIVE_CREDS), fields(XEMM_CREDS)
        if any(new.get(k) == xemm.get(k) for k in ("wallet_address", "private_key")):
            sys.exit("refused: HYPERLIQUID_KEYS/bellman_ford.env holds XEMM's wallet or key; create a dedicated subaccount and API wallet")
        upload({"hyperliquid.env": (LIVE_CREDS.read_bytes(), 0o600)}, LIVE_REMOTE)
        ssh(f"chmod 600 {LIVE_REMOTE}/hyperliquid.env && ls -l {LIVE_REMOTE}/hyperliquid.env")
    elif action in ("check", "reconcile"):
        ssh(f"cd {LIVE_REMOTE} && ./bellman-arb live {action} {creds} " + " ".join(shlex.quote(a) for a in rest))
    elif action in ("validate", "cleanup", "run"):
        if "--allow-real-orders" not in rest:
            sys.exit("real orders: pass --allow-real-orders, with the user's go for this session")
        cmd = f"{LIVE_REMOTE}/bellman-arb live {action} {creds} " + " ".join(shlex.quote(a) for a in rest)
        got = subprocess.run(["ssh", *OPTS, HOST, f"systemd-run --unit {LIVE_UNIT}-session --collect --wait -p WorkingDirectory={LIVE_REMOTE}"
                              f" -p TimeoutStopSec=300 {cmd}"])
        ssh(f"journalctl -u {LIVE_UNIT}-session --no-pager -n 400 -o cat | tail -n 400")
        sys.exit(got.returncode)
    elif action == "logs":
        ssh(f"journalctl -u {LIVE_UNIT} --no-pager -n 400 -o cat")
    else:
        sys.exit(__doc__)


def main():
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "deploy":
        # No default: `docker compose build` moves :local, and the VPS must run a build that was validated.
        deploy(sys.argv[2]) if len(sys.argv) > 2 else sys.exit("deploy needs an image tag, e.g. bellman-hyperliquid:model12")
    elif cmd == "status":
        ssh("python3 -", stdin=STATUS.encode())
    elif cmd == "logs":
        ssh(f"journalctl -u {UNIT_NAME} --no-pager -n {int(sys.argv[2]) if len(sys.argv) > 2 else 50}")
    elif cmd == "pull":
        # It starts over after a dropped or hung connection: every step is idempotent.
        for attempt in range(3):
            if attempt:
                time.sleep(300)
            try:
                dry = "--dry-run" in sys.argv[2:]
                pull(dry)
                if ssh(f"ls {LIVE_REMOTE}/runs/live/current.json 2>/dev/null || true", capture=True).stdout.strip():
                    pull(dry, live=True)
                return
            except subprocess.SubprocessError as e:
                print(f"  attempt {attempt + 1} failed ({getattr(e, 'returncode', 'hung')}: {str(e.cmd[-1])[:60]})", flush=True)
        sys.exit(1)
    elif cmd == "live":
        live(sys.argv[2:])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
