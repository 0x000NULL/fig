"""Fig's files for the Fruit Basket site (projects.ethanaldrich.net/site/fruit-basket/fig/).

usage: python scripts/site-data.py [--out target/site/fig] [--no-build] [--compat-only]
       python scripts/site-data.py --self-test

Writes, like Pear's:
- fig-win-x64-nightly.zip    the player built from HEAD with `--profile dist`, packaged as
                             release.yml packages Windows (fig-<commit>-windows-x64/)
- fig-win-x64-nightly.zip.sha256   `sha256sum --text` format
- NIGHTLY                    build (commit), date (UTC), platform, asset
- compat.txt                 title<TAB>serial<TAB>status<TAB>notes for the launcher

It never touches the site repo or deploys: copy the files into site/fruit-basket/fig/ (or hand
the zip to the site's publish-build.sh), then build, sign and deploy there.

compat.txt. Each [[title]] of tests/compat.toml has its status and note in STATUS below; a new
entry without one is an error, so every row is a decision. Entries for the same game (sotn and
sotn-save, or a game's discs) are one row, at the best status any of them reached, with the
notes of every entry at that status joined in file order. A game's releases are separate rows
(the region, the cue name's first parenthesis: Spyro (USA) and Spyro (Europe, Australia)), each
with its own serial; the launcher matches by serial first.
The title is the launcher's display_title of the cue sheet's name. The serial is the disc's
product code, from the boot file compat.toml pins (SYSTEM.CNF's BOOT: SLUS_000.67 -> SLUS-00067),
so no disc is needed; for a multi-disc game it is the first disc's. The status words are the
launcher's: playable, in-game, menus, boots, nothing. Nothing here is playable: no game has been
finished on Fig.
"""
import argparse, datetime, hashlib, os, re, subprocess, sys, tomllib, zipfile

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RANK = {"nothing": 0, "boots": 1, "menus": 2, "in-game": 3, "playable": 4}
PACKAGE_FILES = ["README.md", "LICENSE", "QUICKSTART.md", "CHANGELOG.md"]

# compat.toml entry -> (status, note). Notes describe the furthest checked point (a reviewed
# checkpoint, or the M6 listening pass).
STATUS = {
    "sotn": ("menus", "the Konami logo movie to the title screen"),
    "sotn-save": ("in-game", "the prologue won and Alucard played to the first save room; saves, and continues after a reboot"),
    "crash": ("in-game", "N. Sanity Beach"),
    "spyro": ("in-game", "the Artisans world: Nestor freed"),
    "spyro-pal": ("in-game", "PAL, 50 Hz: the Artisans world, Nestor freed"),
    "ff7-disc1": ("in-game", "the opening movie over Midgar into the bombing mission"),
    "ff7-battle": ("in-game", "the opening into the first battle, won"),
    "ff7-disc2": ("menus", "a New Game on disc 2 asks for disc 1, and the swap is accepted"),
    "ff7-disc3": ("nothing", "not run yet"),
    "mgs-disc1": ("boots", "the opening briefing"),
    "mgs-disc2": ("menus", "a New Game on disc 2 asks for disc 1, and the swap is accepted"),
    "mgs-dock": ("in-game", "the dock, in play after the first codec call"),
    "tekken3": ("in-game", "an Arcade fight to its end: two KOs, then the game-over screen"),
    "tekken3-save": ("menus", "options saved to the memory card, and loaded after a reboot"),
    "ff9-disc1": ("menus", "a New Game into the opening credits movie"),
}


def display_title(file_name):
    """The launcher's display_title (fruitBasketLauncer/src/library.rs)."""
    stem = os.path.splitext(os.path.basename(file_name))[0]
    out, depth = [], 0
    for c in stem:
        if c in "([":
            depth += 1
        elif c in ")]":
            depth = max(depth - 1, 0)
        elif depth == 0:
            out.append(c)
    parts = []
    for p in "".join(out).split(" - "):
        p = " ".join(p.split())
        head, sep, art = p.rpartition(", ")
        parts.append(f"{art} {head}" if sep and art in ("The", "A", "An") else p)
    return ": ".join(parts)


def region(file_name):
    """The release: the cue name's first parenthesis, "USA" or "Europe, Australia"."""
    m = re.search(r"\(([^)]*)\)", os.path.basename(file_name))
    return m[1] if m else ""


def norm(title):
    return "".join(c.lower() for c in title if c.isascii() and c.isalnum())


def serial(boot_path):
    """The product code from a boot file name: TEKKEN3\\SLUS_004.02;1 -> SLUS-00402."""
    name = re.split(r"[\\/:]", boot_path)[-1].split(";")[0].upper()
    m = re.fullmatch(r"([A-Z]{4})[_-](\d{3})\.(\d{2})", name)
    return f"{m[1]}-{m[2]}{m[3]}" if m else ""


def compat_rows(titles=None, status=STATUS):
    if titles is None:
        with open(os.path.join(root, "tests", "compat.toml"), "rb") as f:
            titles = tomllib.load(f)["title"]
    missing = [t["name"] for t in titles if t["name"] not in status]
    if missing:
        sys.exit(f"no STATUS entry for {', '.join(missing)}: add one in scripts/site-data.py")
    best, codes = {}, {}
    for t in titles:
        st, note = status[t["name"]]
        title = display_title(t["cue"])
        key = (norm(title), region(t["cue"]))
        codes.setdefault(key, serial(t.get("boot", {}).get("path", "")))
        if key not in best or RANK[st] > RANK[best[key][1]]:
            best[key] = (title, st, [note])
        elif RANK[st] == RANK[best[key][1]] and note not in best[key][2]:
            # several entries at the best status: every note, in file order
            best[key][2].append(note)
    rows = [(title, codes[k], st, "; ".join(notes)) for k, (title, st, notes) in best.items()]
    return sorted(rows, key=lambda r: (-RANK[r[2]], r[0].lower()))


def self_test():
    """The merge and serial rules, and that a title without a STATUS row is an error."""
    c1 = "Game, The (USA) (Disc 1)/Game, The (USA) (Disc 1).cue"
    c2 = "Game, The (USA) (Disc 2)/Game, The (USA) (Disc 2).cue"
    titles = [
        {"name": "a", "cue": c1, "boot": {"path": "SLUS_012.34;1"}},
        {"name": "b", "cue": c1, "boot": {"path": "SLUS_012.34;1"}},
        {"name": "c", "cue": c2, "boot": {"path": "SLUS_012.35;1"}},
    ]
    status = {"a": ("menus", "menu"), "b": ("in-game", "level 1"), "c": ("in-game", "level 2")}
    got = compat_rows(titles, status)
    assert got == [("The Game", "SLUS-01234", "in-game", "level 1; level 2")], got
    eu = "Game, The (Europe) (En,Fr)/Game, The (Europe) (En,Fr).cue"
    pal = compat_rows(titles + [{"name": "e", "cue": eu, "boot": {"path": "SCES_012.36;1"}}], status | {"e": ("menus", "PAL")})
    assert pal == got + [("The Game", "SCES-01236", "menus", "PAL")], pal
    assert serial("TEKKEN3\\SLUS_004.02;1") == "SLUS-00402"
    assert serial("slus_005.94;1") == "SLUS-00594"
    try:
        compat_rows(titles + [{"name": "d", "cue": c1}], status)
    except SystemExit as e:
        assert "no STATUS entry for d" in str(e)
    else:
        raise AssertionError("a title without STATUS must be an error")
    compat_rows()  # every real compat.toml title has its row
    print("site-data self-test: ok")


def git(*args):
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout.strip()


def build_zip(out, commit, build):
    if build:
        subprocess.run(["cargo", "build", "--profile", "dist", "-p", "fig-frontend"], cwd=root, check=True)
    exe = os.path.join(root, "target", "dist", "fig.exe")
    if not os.path.exists(exe):
        sys.exit(f"no {exe}: run without --no-build")
    pkg = f"fig-{commit}-windows-x64"
    asset = os.path.join(out, "fig-win-x64-nightly.zip")
    with zipfile.ZipFile(asset, "w", zipfile.ZIP_DEFLATED) as z:
        for f in PACKAGE_FILES:
            z.write(os.path.join(root, f), f"{pkg}/{f}")
        z.write(exe, f"{pkg}/fig.exe")
    digest = hashlib.sha256(open(asset, "rb").read()).hexdigest()
    name = os.path.basename(asset)
    with open(asset + ".sha256", "w", newline="\n") as f:
        f.write(f"{digest}  {name}\n")
    date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
    with open(os.path.join(out, "NIGHTLY"), "w", newline="\n") as f:
        f.write(f"build\t{commit}\ndate\t{date}\nplatform\twindows-x64\nasset\t{name}\n")
    return name, digest


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", default=os.path.join(root, "target", "site", "fig"))
    ap.add_argument("--no-build", action="store_true", help="package the existing target/dist/fig.exe")
    ap.add_argument("--compat-only", action="store_true", help="write compat.txt only")
    ap.add_argument("--self-test", action="store_true", help="check the compat.txt rules, write nothing")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    os.makedirs(a.out, exist_ok=True)
    rows = compat_rows()
    with open(os.path.join(a.out, "compat.txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write("title\tserial\tstatus\tnotes\n")
        for title, code, status, note in rows:
            f.write(f"{title}\t{code}\t{status}\t{note}\n")
    counts = {s: sum(r[2] == s for r in rows) for s in RANK}
    print(f"compat.txt: {len(rows)} titles " + ", ".join(f"{s} {n}" for s, n in counts.items() if n))
    if a.compat_only:
        return
    if git("status", "--porcelain", "--untracked-files=no"):
        print("warning: the working tree has changes; the nightly is not exactly HEAD", file=sys.stderr)
    commit = git("rev-parse", "--short=7", "HEAD")
    name, digest = build_zip(a.out, commit, not a.no_build)
    print(f"{name}: build {commit}, sha256 {digest}")
    print(f"written to {a.out}")


if __name__ == "__main__":
    main()
