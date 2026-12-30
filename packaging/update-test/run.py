#!/usr/bin/env python3
"""Updates a real, installed easy-bizz, with a release page on this computer.

    run.py <dist folder> <old version> <new version> <secret key file> <tools folder>

Both versions are built with the throwaway key of `sign_release key`
(EASY_BIZZ_UPDATE_TEST_KEY). For machines that are thrown away afterwards: it
installs, uninstalls and deletes the data of easy-bizz.
"""
import http.server, json, os, pathlib, shutil, subprocess, sys, tempfile, threading, time

SYSTEM = {"win32": "windows", "darwin": "macos"}.get(sys.platform, "linux")
HERE = pathlib.Path(__file__).resolve().parent
HOME = pathlib.Path.home()
DIST, OLD, NEW, SECRET, TOOLS = sys.argv[1:6]
DIST, TOOLS = pathlib.Path(DIST).resolve(), pathlib.Path(TOOLS).resolve()
SECRET = str(pathlib.Path(SECRET).resolve())
WORK = pathlib.Path(tempfile.mkdtemp(prefix="easy-bizz-update-"))
EXE = ".exe" if SYSTEM == "windows" else ""

if SYSTEM == "windows":
    LOCAL, ROAMING = pathlib.Path(os.environ["LOCALAPPDATA"]), pathlib.Path(os.environ["APPDATA"])
    UPDATES, DATA = LOCAL / "easy-bizz/updates", ROAMING / "easy-bizz/data"
    CONFIG = DATA = ROAMING / "easy-bizz"
    INSTALLED = LOCAL / "Programs/easy-bizz"
    PROGRAM = INSTALLED / "easy-bizz.exe"
elif SYSTEM == "macos":
    DATA = CONFIG = HOME / "Library/Application Support/easy-bizz"
    UPDATES = DATA / "updates"
    INSTALLED = pathlib.Path("/Applications/easy-bizz.app")
    PROGRAM = INSTALLED / "Contents/MacOS/easy-bizz"
else:
    DATA, CONFIG = HOME / ".local/share/easy-bizz", HOME / ".config/easy-bizz"
    UPDATES = DATA / "updates"
    INSTALLED = PROGRAM = HOME / "Applications/easy-bizz.AppImage"
FOLDER = DATA / "daten"


def say(text):
    print(f"[{time.strftime('%H:%M:%S')}] {text}", flush=True)


def sh(*args, **options):
    args = [str(a) for a in args]
    done = subprocess.run(args, text=True, capture_output=True, encoding="utf-8", errors="replace", **options)
    if done.returncode:
        raise SystemExit(f"{args}: {done.returncode}\n{done.stdout}\n{done.stderr}")
    return done.stdout.strip()


def until(what, ready, most=120):
    end = time.time() + most
    while time.time() < end:
        got = ready()
        if got:
            return got
        time.sleep(0.5)
    dump()
    raise SystemExit(f"FAILED: {what} (after {most} s)")


def check(what, right):
    if not right:
        dump()
        raise SystemExit(f"FAILED: {what}")
    say(f"  ok: {what}")


def dump():
    say(f"journal: {read(UPDATES / 'journal.json')}, settings: {read(CONFIG / 'updates.json')}")
    say(f"running: {programs()}")
    if UPDATES.exists():
        say(f"files: {[str(p.relative_to(UPDATES)) for p in UPDATES.rglob('*')][:40]}")


def read(path):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None


# --- The release page ---------------------------------------------------------

PAGES, CUT = {}, set()


class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = PAGES.get(self.path)
        self.send_response(200 if body is not None else 404)
        self.send_header("Content-Length", str(len(body or b"")))
        self.end_headers()
        if body and self.path in CUT:
            body = body[: len(body) // 2]
            self.close_connection = True
        try:
            self.wfile.write(body or b"")
        except OSError:
            pass

    def log_message(self, *_):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page)
threading.Thread(target=server.serve_forever, daemon=True).start()
HOST = f"http://127.0.0.1:{server.server_address[1]}"


def release(version, file, secret=SECRET):
    """`file` as the one release there is, signed."""
    PAGES.clear()
    CUT.clear()
    name = asset(version)
    folder = WORK / f"release-{version}"
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir()
    import hashlib

    body = pathlib.Path(file).read_bytes()
    sums = folder / "SHA256SUMS.txt"
    sums.write_bytes(f"{hashlib.sha256(body).hexdigest()}  {name}\n".encode())
    signature = subprocess.run([str(TOOLS / f"sign_release{EXE}"), "sign", secret, str(sums)], capture_output=True, check=True).stdout
    files = {name: body, "SHA256SUMS.txt": sums.read_bytes(), "SHA256SUMS.txt.minisig": signature}
    assets = []
    for n, b in files.items():
        PAGES[f"/{version}/{n}"] = b
        assets.append({"name": n, "browser_download_url": f"{HOST}/{version}/{n}"})
    PAGES["/list"] = json.dumps([{"tag_name": f"v{version}", "prerelease": True, "assets": assets}]).encode()
    return f"/{version}/{name}"


def asset(version):
    return {
        "windows": f"easy-bizz-{version}-x86_64-setup.exe",
        "macos": f"easy-bizz-{version}-universal.dmg",
        "linux": f"easy-bizz-{version}-x86_64.AppImage",
    }[SYSTEM]


# --- This computer ------------------------------------------------------------


def programs():
    """The open apps: (pid, arguments), without helpers and workers."""
    found = []
    if SYSTEM == "windows":
        ask = "Get-CimInstance Win32_Process -Filter \"Name='easy-bizz.exe'\" | ForEach-Object { \"$($_.ProcessId)|$($_.CommandLine)\" }"
        lines = sh("powershell", "-NoProfile", "-Command", ask).splitlines()
        found = [tuple(l.split("|", 1)) for l in lines if "|" in l]
    elif SYSTEM == "macos":
        for line in sh("ps", "-axo", "pid=,args=").splitlines():
            pid, args = line.split(None, 1)
            if "easy-bizz.app/Contents/MacOS/easy-bizz" in args and "/bin/" not in args.split()[0]:
                found.append((pid, args))
    else:
        for p in pathlib.Path("/proc").glob("[0-9]*"):
            try:
                if os.readlink(p / "exe").endswith("/usr/bin/easy-bizz"):
                    found.append((p.name, (p / "cmdline").read_bytes().replace(b"\0", b" ").decode()))
            except OSError:
                pass
    ours = [" update ", " update-probe ", " read-document", " worker"]
    return [(int(pid), args) for pid, args in found if not any(o in f"{args} " for o in ours)]


def start(program=PROGRAM, feed="/list", host=HOST):
    env = dict(os.environ, EASY_BIZZ_UPDATE_FEED=host + feed)
    subprocess.Popen([str(program)], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return until("the app opens", programs)


def close():
    """As a person does, with the button of the window."""
    pid = programs()[0][0]
    if SYSTEM == "windows":
        sh("taskkill", "/PID", pid)
    elif SYSTEM == "macos":
        sh(TOOLS / "quit", pid)
    else:
        sh("wmctrl", "-c", "easy-bizz")
    until("the app closes", lambda: not any(p == pid for p, _ in programs()), 30)


def kill():
    for pid, _ in programs():
        if SYSTEM == "windows":
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        else:
            os.kill(pid, 9)
    until("no app runs", lambda: not programs(), 30)


def install(version):
    file = DIST / asset(version)
    if SYSTEM == "windows":
        sh(file, "/S")
    elif SYSTEM == "macos":
        disk = WORK / "disk"
        disk.mkdir(exist_ok=True)
        sh("hdiutil", "attach", "-nobrowse", "-readonly", "-mountpoint", disk, file)
        shutil.rmtree(INSTALLED, ignore_errors=True)
        sh("ditto", disk / "easy-bizz.app", INSTALLED)
        sh("hdiutil", "detach", disk, "-force")
    else:
        INSTALLED.parent.mkdir(exist_ok=True)
        INSTALLED.unlink(missing_ok=True)
        shutil.copy(file, INSTALLED)
        INSTALLED.chmod(0o755)


def is_installed(version):
    done = subprocess.run([str(PROGRAM), "update-probe", "version", version], stdin=subprocess.DEVNULL)
    return done.returncode == 0


def tool(name, *args):
    return sh(TOOLS / f"{name}{EXE}", *args)


def has_data():
    # A Linux runner has no key store, and a Mac asks before another version
    # reads the key unless both are signed with a Developer ID.
    return SYSTEM == "windows"


def fresh(data=True):
    """The old version, just installed, with data and nothing else."""
    kill()
    for folder in {UPDATES, DATA, CONFIG}:
        for _ in range(20):
            shutil.rmtree(folder, ignore_errors=True)
            if not folder.exists():
                break
            time.sleep(0.5)
    install(OLD)
    check(f"{OLD} is installed", is_installed(OLD))
    if data and has_data():
        DATA.mkdir(parents=True, exist_ok=True)
        tool("update_data", "create", FOLDER)


def documents(count="40"):
    if has_data():
        check("the data is whole", tool("update_data", "count", FOLDER) == count)


def copies():
    folder = FOLDER / "vor-update"
    return sorted(p.name for p in folder.glob("*.zip")) if folder.exists() else []


def ready():
    return read(UPDATES / "ready/ready.json")


def phase():
    journal = read(UPDATES / "journal.json")
    return journal and journal["phase"]


def fault(kind, version):
    """An installer whose program does not work."""
    program = WORK / f"{kind}{EXE}"
    env = dict(os.environ, FAULT=kind, VERSION=version, GOOD=str(WORK / f"good{EXE}"), GOOD_VERSION=NEW, DATA=str(FOLDER))
    sh("rustc", "--edition", "2024", "-O", HERE / "fault.rs", "-o", program, env=env)
    file = WORK / asset(version)
    if SYSTEM == "windows":
        nsis = r"C:\Program Files (x86)\NSIS\makensis.exe"
        root = HERE.parent.parent
        defines = {"VERSION": version, "EXE": program, "SRC": root, "NOTICES": root / "LICENSE-MIT", "OUTFILE": file}
        sh(nsis, "-V2", "-INPUTCHARSET", "UTF8", "-NOCD", *[f"-D{k}={v}" for k, v in defines.items()], root / "packaging/windows/installer.nsi")
    elif SYSTEM == "macos":
        app = WORK / f"{kind}-app" / "easy-bizz.app"
        sh("ditto", INSTALLED, app)
        shutil.copy(program, app / "Contents/MacOS/easy-bizz")
        sh("codesign", "--force", "--sign", "-", app)
        sh("hdiutil", "create", "-volname", "easy-bizz", "-srcfolder", app.parent, "-fs", "HFS+", "-ov", file)
    else:
        shutil.copy(program, file)
    return file


# --- What a shop can run into -------------------------------------------------


def closing():
    release(NEW, DIST / asset(NEW))
    start()
    until("it is downloaded and verified", ready)
    # While the app is open a helper changes nothing.
    helper = UPDATES / "early"
    helper.mkdir()
    place = {"windows": {"Windows": str(INSTALLED)}, "macos": {"Mac": str(INSTALLED)}, "linux": {"AppImage": str(INSTALLED)}}[SYSTEM]
    (UPDATES / "place.json").write_text(json.dumps(place))
    program = PROGRAM
    if SYSTEM != "macos":
        program = helper / PROGRAM.name
        shutil.copy(PROGRAM, program)
    began = time.time()
    subprocess.run([str(program), "update", "quiet"], stdin=subprocess.DEVNULL, timeout=150)
    check(f"the open app was left alone (waited {time.time() - began:.0f} s)", is_installed(OLD) and programs() and ready())
    shutil.rmtree(helper, ignore_errors=True)

    close()
    until("the new version is in place", lambda: phase() == "Trying" and not ready())
    check(f"{NEW} is installed", is_installed(NEW))
    if SYSTEM == "windows":
        shutil.copy(PROGRAM, WORK / f"good{EXE}")
    time.sleep(3)
    check("no window opened by itself", not programs())
    if has_data():
        check("the data was copied before", len(copies()) == 1 and f"-vor-{NEW}." in copies()[0])
    start()
    until("the new version says that it works", lambda: phase() is None)
    time.sleep(5)
    check("it stays open", len(programs()) == 1)
    kill()
    documents()


def next_start():
    release(NEW, DIST / asset(NEW))
    start()
    until("it is downloaded and verified", ready)
    kill()  # As if the computer went off.
    check("nothing was installed", is_installed(OLD))
    start()
    until("the new version opened", lambda: programs() and not ready() and phase() is None)
    check(f"{NEW} is installed", is_installed(NEW))
    kill()
    documents()


def stays_old(what, seconds=25):
    start()
    time.sleep(seconds)
    check(f"{what}: nothing is ready, the app runs", not ready() and programs())
    close()
    time.sleep(5)
    check(f"{OLD} is still there", is_installed(OLD))
    documents()


def broken_download():
    path = release(NEW, DIST / asset(NEW))
    CUT.add(path)
    stays_old("half a file", 60)
    CUT.clear()
    PAGES[path] = PAGES[path][:-1] + b"?"
    stays_old("a changed file")


def wrong_signature():
    other = str(WORK / "other.key")
    tool("sign_release", "key", other)
    release(NEW, DIST / asset(NEW), other)
    stays_old("a stranger's signature")


def no_internet():
    start(host="http://127.0.0.1:9")
    time.sleep(40)
    check("no internet: the app runs", len(programs()) == 1 and not ready())
    close()
    check(f"{OLD} is still there", is_installed(OLD))


def goes_back(kind, version, why):
    release(version, fault(kind, version))
    start()
    until("it is downloaded and verified", ready)
    close()
    until("it went back", lambda: phase() == {"Back": why})
    check(f"{OLD} is installed again", is_installed(OLD))
    check("the version is not tried again", read(CONFIG / "updates.json")["skipped"] == [version])
    documents()
    if kind == "blind" and has_data():
        aside = [p.name for p in DATA.iterdir() if "-nach-" in p.name]
        check(f"what the new version left is kept aside {aside}", len(aside) == 1)
    start()
    time.sleep(20)
    check("the old version runs, and does not fetch it again", programs() and not ready())
    kill()


def dead():
    goes_back("dead", "9.9.8", "Start")


def blind():
    goes_back("blind", "9.9.9", "Data")


def published():
    """From what shops have: 0.1.5 cannot update itself, so by hand once."""
    import hashlib, urllib.request

    setup = WORK / "easy-bizz-0.1.5-setup.exe"
    urllib.request.urlretrieve("https://github.com/Niach/easy-bizz/releases/download/v0.1.5/easy-bizz-0.1.5-x86_64-setup.exe", setup)
    known = "cda1d8d011d092484eff259d089defdb87426601799780505121928214c9236d"
    check("0.1.5 is what was published", hashlib.sha256(setup.read_bytes()).hexdigest() == known)
    sh(setup, "/S")
    subprocess.Popen([str(PROGRAM)])
    until("0.1.5 opened the data", lambda: programs() and copies())
    time.sleep(5)
    kill()
    install(OLD)
    start(feed="/nothing")
    until(f"{OLD} opened the data", lambda: any(f"-vor-{OLD}." in c for c in copies()))
    time.sleep(5)
    kill()
    documents()
    release(NEW, DIST / asset(NEW))
    start()
    until("it is downloaded and verified", ready)
    close()
    until("the new version is in place", lambda: phase() == "Trying" and not ready())
    check(f"{NEW} is installed", is_installed(NEW))
    start()
    until("the new version says that it works", lambda: phase() is None)
    kill()
    check("three copies at most", len(copies()) == 3)
    documents()


SCENES = [closing, next_start, broken_download, wrong_signature, no_internet, dead]
if has_data():
    SCENES += [blind, published]
for scene in SCENES:
    say(f"== {scene.__name__}: {(scene.__doc__ or '').strip()}")
    fresh()
    scene()
kill()
say("ALL OK")
