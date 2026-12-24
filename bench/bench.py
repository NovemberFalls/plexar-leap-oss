"""Times Leap on small web, Word and Excel tasks and checks each result.

    python bench/bench.py [--planner claude] [--repeat 3] [--only web-find,...]
    python bench/bench.py --human        # the same tasks, done by you, with the same clock and checks

It takes the mouse. Everything on screen is made up. Needs Windows, Edge, Word, Excel, `pip install openpyxl python-docx`
and `cargo build --release -p plexar-leap`. The estimate for a person comes from the Keystroke-Level Model and reading
at 238 words a minute; it assumes no mistakes and no pauses. It is a calculation, not a measurement.
"""
import argparse, json, re, statistics, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

import docx, openpyxl

ROOT = Path(__file__).resolve().parent.parent
LEAP = ROOT / "clients" / "target" / "release" / "leap.exe"
WORK = Path(tempfile.gettempdir()) / "leap-bench"
LAPTOPS = [("Aster 13", 899, 1.4), ("Birch 14", 749, 1.7), ("Cedar 14", 1099, 1.1), ("Dune 15", 820, 1.3),
           ("Elm 16", 690, 2.2), ("Fjord 13", 949, 1.0), ("Grove 15", 879, 1.6), ("Heron 14", 780, 1.5)]
SUPPLIERS = [("Northwind", 48, "3 days"), ("Bluebird", 41, "9 days"), ("Kestrel", 44, "2 days"), ("Osprey", 52, "1 day")]
SENT = []


def page(path):
    link = lambda to, text: f'<p><a href="{to}">{text}</a></p>'
    if path == "/shop":
        return "Laptops", "".join(link(f"/shop/{i}", n) for i, (n, _, _) in enumerate(LAPTOPS))
    if path.startswith("/shop/"):
        name, price, kg = LAPTOPS[int(path[6:])]
        return name, (f"<p>Price: ${price}</p><p>Weight: {kg} kg</p><p>A quiet laptop with a bright screen.</p>"
                      f'<form action="/send"><button name="cart" value="{name}">Add to cart</button></form>' + link("/shop", "All laptops"))
    if path == "/suppliers":
        return "Suppliers", "".join(link(f"/suppliers/{i}", n) for i, (n, _, _) in enumerate(SUPPLIERS)) + link("/order", "Place an order")
    if path.startswith("/suppliers/"):
        name, price, days = SUPPLIERS[int(path[11:])]
        return name, f"<p>A box of paper: ${price}</p><p>Delivery: {days}</p>" + link("/suppliers", "All suppliers")
    if path == "/order":
        return "Order", ('<form action="/send"><p><label>Supplier <input name="supplier"></label></p><p><label>Boxes <input name="boxes">'
                         '</label></p><p><label>Note <input name="note"></label></p><button>Send order</button></form>')
    return "Received", "<p>Thank you.</p>"


class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        url = urlparse(self.path)
        if url.path == "/send":
            SENT.append((time.time(), {k: v[0] for k, v in parse_qs(url.query).items()}))
        title, body = page(url.path)
        out = f"<!doctype html><title>{title}</title><style>body{{font:18px sans-serif;margin:40px}}</style><h1>{title}</h1>{body}".encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.end_headers()
        self.wfile.write(out)

    def log_message(self, *_):
        pass


def letter(path):
    d = docx.Document()
    for t in ("Project update", "Dear Mr Smith,", "The first phase of the work ends on 3 March. The cost is 4,200 euros.",
              "Mr Smith asked for a second offer. We will send it next week.", "Kind regards,", "The project team"):
        d.add_paragraph(t)
    d.save(path)


def letter_ok(path):
    d = docx.Document(path)
    text = "\n".join(p.text for p in d.paragraphs)
    first = d.paragraphs[0]
    bold = bool(first.runs) and all(r.bold for r in first.runs if r.text.strip()) or "Heading" in first.style.name
    return "Smith" not in text and text.count("Mr Jones") == 2 and "10 March" in text and "3 March" not in text and bold


def sales(path):
    b = openpyxl.Workbook()
    s = b.active
    s.append(["Product", "Units", "Price"])
    for row in (("Pens", 120, 2), ("Paper", 45, 9), ("Folders", 60, 4), ("Staplers", 12, 15), ("Markers", 80, 3), ("Labels", 200, 1)):
        s.append(row)
    b.save(path)


def sales_ok(path):
    s = openpyxl.load_workbook(path, data_only=True).active
    f = openpyxl.load_workbook(path).active
    got = [s.cell(r, 4).value for r in range(2, 9)]
    return got == [240, 405, 240, 180, 240, 200, 1505] and str(f["D2"].value).startswith("=") and bool(f["A1"].font.bold)


def sent(**want):
    return lambda _: len(SENT) == 1 and all(str(SENT[0][1].get(k, "")).strip().lower() == v for k, v in want.items())


# person: (keys typed, places pointed at and clicked, decisions, words read, page loads)
TASKS = {
    "web-find": dict(app="msedge", start="/shop", check=sent(cart="dune 15"), person=(0, 17, 9, 8 * 15, 17),
                     say="Look at every laptop on this site and add the lightest one that costs under 900 dollars to the cart"),
    "web-order": dict(app="msedge", start="/suppliers", check=sent(supplier="kestrel", boxes="12", note="ring the bell"), person=(22, 13, 9, 4 * 8, 10),
                      say="Look at every supplier here. Order 12 boxes from the cheapest one that delivers within 5 days, with the note: ring the bell"),
    "word-edit": dict(app="winword", make=letter, ext="docx", check=letter_ok, person=(24, 9, 6, 40, 0),
                      say="Change Mr Smith to Mr Jones everywhere, change the date to 10 March, make the first line bold, and save"),
    "excel-edit": dict(app="excel", make=sales, ext="xlsx", check=sales_ok, person=(28, 7, 6, 25, 0),
                       say="Add a column Total with units times price for each product, put the sum of the totals under it, make the header row bold, and save"),
}


def person_estimate(keys, points, decisions, words, loads):
    # Card, Moran and Newell: 0.28 s a key, 1.1 s to point, 0.2 s a click, 1.35 s to decide, 0.4 s to change hands.
    return keys * 0.28 + points * 1.3 + decisions * 1.35 + words / 238 * 60 + loads * 0.2 + (0.8 if keys else 0)


def stop_edge():
    subprocess.run(["powershell", "-NoProfile", "-Command", "Get-CimInstance Win32_Process -Filter \"name='msedge.exe'\" | "
                    "? {$_.CommandLine -match 'leap-bench'} | % {Stop-Process -Id $_.ProcessId -Force -EA 0}"], capture_output=True)
    time.sleep(1)


def close_office(app, path):
    kind, items = ("Word", "Documents") if app == "winword" else ("Excel", "Workbooks")
    subprocess.run(["powershell", "-NoProfile", "-Command", f"$d=[Runtime.InteropServices.Marshal]::BindToMoniker('{path}'); $a=$d.Application; "
                    f"$d.Saved=$true; $d.Close($false); if($a.{items}.Count -eq 0){{$a.Quit()}}"], capture_output=True)
    time.sleep(2)


def say_yes(leap):
    """The app does not ask before keys that can send or change something; the terminal does, and drops early answers."""
    end = time.time() + 300
    try:
        while leap.poll() is None:
            if time.time() > end:
                leap.kill()
            leap.stdin.write("a\n")
            leap.stdin.flush()
            time.sleep(0.1)
    except OSError:
        pass


def once(name, task, planner, n, port):
    SENT.clear()
    path = WORK / f"{name}-{n}-{int(time.time())}.{task.get('ext', 'txt')}"
    if "start" in task:
        stop_edge()
        subprocess.Popen(["powershell", "-NoProfile", "-Command", f"Start-Process msedge '--user-data-dir={WORK}\\leap-bench-edge --no-first-run "
                          f"--app=http://127.0.0.1:{port}{task['start']}'"])
        time.sleep(6)
    else:
        task["make"](path)
        subprocess.run(["powershell", "-NoProfile", "-Command", f"Start-Process '{path}'"])
        time.sleep(10)
    out, code = "", 0
    if planner is None:
        input(f"\n{name}: {task['say']}.\nEnter starts the clock.")
        began = time.time()
        input("Enter stops it.")
        took = time.time() - began
    else:
        began = time.time()
        leap = subprocess.Popen([LEAP, "--yes", "--app", task["app"], "--planner", planner, "--task", task["say"]], stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
        threading.Thread(target=say_yes, args=(leap,), daemon=True).start()
        out = leap.stdout.read()
        code, took = leap.wait(), time.time() - began
    try:
        ok = bool(task["check"](path))
    except Exception as e:  # not saved, or still open
        ok, out = False, out + f"\ncheck: {e}"
    if "start" in task:
        stop_edge()
    else:
        close_office(task["app"], path)
    turns = [(int(a), int(b)) for a, b in re.findall(r"\((\d+) ms to first word, (\d+) ms for the turn\)", out)]
    (WORK / f"{name}-{n}.log").write_text(out, encoding="utf-8")
    return dict(task=name, ok=ok, seconds=round(took, 1), turns=len(turns), steps=len(re.findall(r"^  ok ", out, re.M)),
                first_word_ms=[a for a, _ in turns], turn_ms=[b for _, b in turns], exit=code)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--planner", default="claude")
    p.add_argument("--repeat", type=int, default=3)
    p.add_argument("--only", default=",".join(TASKS))
    p.add_argument("--human", action="store_true")
    a = p.parse_args()
    planner = None if a.human else a.planner
    WORK.mkdir(exist_ok=True)
    site = ThreadingHTTPServer(("127.0.0.1", 0), Site)
    site.handle_error = lambda *_: None  # Edge was closed
    threading.Thread(target=site.serve_forever, daemon=True).start()
    rows = []
    for name in a.only.split(","):
        for n in range(a.repeat):
            rows.append(once(name, TASKS[name], planner, n, site.server_port))
            print(json.dumps(rows[-1]), flush=True)
    who = planner or "you"
    print(f"\n| Task | {who}: right | {who}: median | A person, calculated |\n|---|---|---|---|")
    for name in a.only.split(","):
        mine = [r for r in rows if r["task"] == name]
        good = [r["seconds"] for r in mine if r["ok"]]
        print(f"| {name} | {len(good)} of {len(mine)} | {f'{statistics.median(good):.0f} s' if good else '-'} | {person_estimate(*TASKS[name]['person']):.0f} s |")
    (WORK / f"result-{who.replace(':', '-')}.json").write_text(json.dumps(rows, indent=1))


if __name__ == "__main__":
    assert abs(person_estimate(10, 1, 1, 238, 0) - (2.8 + 1.3 + 1.35 + 60 + 0.8)) < 1e-6
    sys.exit(main())
