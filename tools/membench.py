"""Measures the RAM, idle CPU time, speed and size of Fang, and prints a table.

    cargo build --release
    python tools/membench.py [--check] [path of fang.exe]

RAM is what only the browser and its page processes use, as in the task manager. Everything
runs on a desktop that nobody sees, with an empty profile and with pages that this script makes
itself, so the numbers of two versions can be compared. With `--check`, too high numbers are an
error. These limits are generous, because CI computers differ.
"""

import ctypes
import http.server
import os
import subprocess
import sys
import tempfile
import threading
import time
from ctypes import wintypes

# The budget in docs/PLAN.md, and what CI accepts at most.
LIMITS = {
    "empty": 30,
    "article": 80,
    "table": 80,
    "boxes": 80,
    "tabs": 150,
    "exe": 30,
    "cpu": 1000,
    "time": 10000,
}
IDLE = 5
TABS = 5

WORDS = "Bir tarayıcı sayfayı okur, kutulara böler ve her kutuyu ekrana çizer.".split()


def text(count, at):
    return " ".join(WORDS[(at + i * 7 // 3) % len(WORDS)] for i in range(count))


def article():
    parts = [
        f"<h2>{text(4, n)}</h2><p>{text(90, n)} <a href='/{n}'>{text(3, n)}</a> {text(60, n + 5)}</p>"
        for n in range(150)
    ]
    css = "body{max-width:700px;margin:auto;font:16px/1.5 sans-serif} a{color:#06c}"
    return page(css, "".join(parts))


def table():
    rows = [
        f"<tr><td>{n}.<td><a href='/{n}'>{text(8, n)}</a><td>{n * 37 % 911}" for n in range(1500)
    ]
    css = "table{width:90%;border-collapse:collapse} td{border:1px solid #ccc;padding:4px}"
    return page(css, "<table>" + "".join(rows) + "</table>")


def boxes():
    cards = [f"<li><b>{text(3, n)}</b><p>{text(25, n)}</p></li>" for n in range(400)]
    css = """header{position:sticky;top:0;display:flex;gap:12px;background:#eee;padding:12px}
        main{display:grid;grid-template-columns:200px 1fr;gap:16px}
        nav{position:sticky;top:50px;height:400px;overflow:auto;background:#f8f8f8}
        ul{display:flex;flex-wrap:wrap;gap:12px;padding:0;margin:0}
        li{flex:1 1 220px;border:1px solid #ddd;padding:8px;list-style:none}"""
    links = "".join(f"<p><a href='/{n}'>{text(3, n)}</a></p>" for n in range(60))
    top = "".join(f"<a href='/'>{word}</a>" for word in WORDS[:6])
    return page(css, f"<header>{top}</header><main><nav>{links}</nav><ul>{''.join(cards)}</ul></main>")


def page(css, body):
    return f"<!DOCTYPE html><meta charset=utf-8><title>x</title><style>{css}</style>{body}".encode()


PAGES = {"article": article(), "table": table(), "boxes": boxes()}


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = PAGES.get(self.path.strip("/").split("?")[0])
        self.send_response(200 if body else 404)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body or b"")))
        self.end_headers()
        self.wfile.write(body or b"")

    def log_message(self, *_):
        pass


kernel = ctypes.WinDLL("kernel32", use_last_error=True)
user = ctypes.WinDLL("user32", use_last_error=True)
HANDLE = ctypes.c_void_p
for function in (kernel.CreateJobObjectW, kernel.OpenProcess, user.CreateDesktopW):
    function.restype = HANDLE
DESKTOP = f"fang-membench-{os.getpid()}"


class Startup(ctypes.Structure):
    _fields_ = (
        [("size", wintypes.DWORD)]
        + [(name, wintypes.LPWSTR) for name in ("reserved", "desktop", "title")]
        + [(f"number{n}", wintypes.DWORD) for n in range(8)]
        + [("show", wintypes.WORD), ("more", wintypes.WORD), ("data", HANDLE)]
        + [(name, HANDLE) for name in ("input", "output", "error")]
    )


class Started(ctypes.Structure):
    _fields_ = [
        ("process", HANDLE),
        ("thread", HANDLE),
        ("pid", wintypes.DWORD),
        ("tid", wintypes.DWORD),
    ]


class Memory(ctypes.Structure):
    _fields_ = (
        [("size", wintypes.DWORD), ("faults", wintypes.DWORD)]
        + [(f"number{n}", ctypes.c_size_t) for n in range(9)]
        + [("private", ctypes.c_size_t), ("shared", ctypes.c_uint64)]
    )


def check(ok, what):
    if not ok:
        raise ctypes.WinError(ctypes.get_last_error(), what)
    return ok


class Browser:
    """All processes of one browser. They end together with the job."""

    def __init__(self, exe):
        self.exe = exe
        self.job = check(kernel.CreateJobObjectW(None, None), "job")
        self.folder = tempfile.TemporaryDirectory(prefix="fang-membench-", ignore_cleanup_errors=True)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        kernel.TerminateJobObject(HANDLE(self.job), 1)
        kernel.CloseHandle(HANDLE(self.job))
        time.sleep(0.5)
        self.folder.cleanup()

    def open(self, address=""):
        """The first call starts the browser, the next ones add a tab."""
        startup, started = Startup(), Started()
        startup.size, startup.desktop = ctypes.sizeof(startup), DESKTOP
        line = subprocess.list2cmdline(
            [self.exe, "--profile-dir", self.folder.name] + ([address] if address else [])
        )
        # Suspended, so that nothing runs outside of the job.
        ok = kernel.CreateProcessW(
            None, ctypes.create_unicode_buffer(line), None, None, False, 4, None, None,
            ctypes.byref(startup), ctypes.byref(started),
        )
        check(ok, "start")
        ok = kernel.AssignProcessToJobObject(HANDLE(self.job), HANDLE(started.process))
        if not ok:
            kernel.TerminateProcess(HANDLE(started.process), 1)
            check(ok, "job of the browser")
        kernel.ResumeThread(HANDLE(started.thread))
        kernel.CloseHandle(HANDLE(started.thread))
        kernel.CloseHandle(HANDLE(started.process))

    def state(self):
        """RAM in MB, CPU time in ms, and the number of processes."""
        ids = (ctypes.c_size_t * 257)()
        size = ctypes.sizeof(ids)
        check(
            kernel.QueryInformationJobObject(HANDLE(self.job), 3, ids, size, None), "list of processes"
        )
        count = ctypes.cast(ids, ctypes.POINTER(wintypes.DWORD))[1]
        ram, cpu, found = 0, 0, 0
        for pid in ids[1 : 1 + count]:
            process = kernel.OpenProcess(0x1000, False, wintypes.DWORD(pid))
            if not process:
                continue
            memory, times = Memory(), [ctypes.c_uint64() for _ in range(4)]
            memory.size = ctypes.sizeof(memory)
            if kernel.K32GetProcessMemoryInfo(HANDLE(process), ctypes.byref(memory), memory.size):
                kernel.GetProcessTimes(HANDLE(process), *map(ctypes.byref, times))
                ram += memory.private
                cpu += times[2].value + times[3].value
                found += 1
            kernel.CloseHandle(HANDLE(process))
        return ram / 2**20, cpu / 1e4, found

    def settle(self):
        """Waits until nothing works any more, then measures."""
        time.sleep(1.5)
        before = self.state()
        for _ in range(20):
            time.sleep(1)
            now = self.state()
            if now[1] - before[1] < 20 and now[2] == before[2] > 0:
                break
            before = now
        start = self.state()
        time.sleep(IDLE)
        ram, cpu, count = self.state()
        if not count:
            sys.exit("the browser ended by itself")
        return ram, cpu - start[1], count


def main():
    args = sys.argv[1:]
    strict = "--check" in args
    args = [arg for arg in args if arg != "--check"]
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    exe = os.path.abspath(args[0] if args else os.path.join(root, "target", "release", "fang.exe"))
    if not os.path.exists(exe):
        sys.exit(f"{exe} is missing: cargo build --release")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    site = f"http://127.0.0.1:{server.server_port}/"
    check(user.CreateDesktopW(DESKTOP, None, None, 0, 0x10000000, None), "desktop")

    rows, worst = [], []

    def limit(name, value, unit):
        if value > LIMITS[name]:
            worst.append(f"{name}: {value:.1f} {unit}, at most {LIMITS[name]}")

    def ram(name, title, addresses):
        with Browser(exe) as browser:
            for address in addresses:
                browser.open(address)
                time.sleep(1.5)
            used, cpu, count = browser.settle()
        if count < 1 + (addresses != [""]) * len(addresses):
            worst.append(f"{name}: only {count} processes, so some page was not open")
        limit(name, used, "MB")
        limit("cpu", cpu, "ms")
        rows.append((title, f"{used:.1f} MB", f"{cpu:.0f} ms", str(count)))

    ram("empty", "Boş sekme", [""])
    for name, title in [("article", "Makale"), ("table", "1500 satırlık tablo"), ("boxes", "Flex, grid, sticky")]:
        ram(name, title, [site + name])
    names = list(PAGES)
    ram("tabs", f"{TABS} sekme, hepsi yüklü", [f"{site}{names[n % 3]}?{n}" for n in range(TABS)])

    print(f"| Durum | RAM | {IDLE} saniyede işlemci (boşta) | Süreç |\n|---|---|---|---|")
    for row in rows:
        print("| " + " | ".join(row) + " |")

    print("\n| Açılıştan resme kadar süre (`--screenshot`, 5 denemenin en iyisi) | |\n|---|---|")
    with tempfile.TemporaryDirectory(prefix="fang-membench-") as folder:
        for name in PAGES:
            best = float("inf")
            for _ in range(5):
                start = time.perf_counter()
                picture = os.path.join(folder, "x.png")
                command = [exe, "--profile-dir", folder, "--screenshot", picture, site + name]
                subprocess.run(command, check=True, timeout=120)
                best = min(best, (time.perf_counter() - start) * 1000)
            limit("time", best, "ms")
            print(f"| {name} | {best:.0f} ms |")
    size = os.path.getsize(exe) / 2**20
    limit("exe", size, "MB")
    print(f"\nProgram: {size:.1f} MB")
    for line in worst:
        print("TOO MUCH:", line, file=sys.stderr)
    sys.exit(1 if strict and worst else 0)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
