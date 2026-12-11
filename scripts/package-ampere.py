"""Assemble the independent FUNK beta from a pinned, original upstream package.
No third-party runtime DLLs, external mod DLL or game files are fetched/bundled here.
"""
import argparse
import hashlib
import pathlib
import shutil
import stat
import subprocess
import tempfile
import urllib.request
import zipfile

UPSTREAM = "https://github.com/funkyraptorzz/funk-larp/releases/download/v1.3.1/funk-larp-v1.3.1-win64.zip"
UPSTREAM_SHA256 = "b3562f6195eb7e17f3abf065fc74e7c8b2bca54fca09d9bc41d2ce5b54feb1b1"
NAME = "FUNK-RTX20-30-v1.3.1-beta.1"

def sha256(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()

def extract_checked(archive, dest):
    seen = set()
    with zipfile.ZipFile(archive) as z:
        if sum(e.file_size for e in z.infolist()) > 512 * 1024 * 1024:
            raise ValueError("Unexpected upstream archive size")
        for entry in z.infolist():
            name = entry.filename.replace("\\", "/").rstrip("/")
            p = pathlib.PurePosixPath(name)
            if (not name or p.is_absolute() or ".." in p.parts or
                    any(":" in x or x.endswith((" ", ".")) for x in p.parts) or
                    stat.S_ISLNK(entry.external_attr >> 16)):
                raise ValueError(f"Unsafe archive entry {entry.filename!r}")
            key = p.as_posix().casefold()
            if key in seen:
                raise ValueError(f"Duplicate archive entry {entry.filename!r}")
            seen.add(key)
            target = dest.joinpath(*p.parts)
            if entry.is_dir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with z.open(entry) as src, target.open("xb") as out:
                    shutil.copyfileobj(src, out)

def write_cmd(path, extra=""):
    lines = ["@echo off", 'powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0bin\\launch-funk.ps1" ' + extra + " %*",
             'set "rc=%ERRORLEVEL%"', "pause", "exit /b %rc%"]
    path.write_bytes(("\r\n".join(lines) + "\r\n").encode("ascii"))

def package(exe, output, root):
    output = output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    exe = exe.resolve()
    if not exe.is_file() or exe.stat().st_size < 1024:
        raise ValueError("Missing compiled Windows executable")
    with exe.open("rb") as f:
        if f.read(2) != b"MZ":
            raise ValueError("Expected Windows PE executable")
    with tempfile.TemporaryDirectory() as work:
        work = pathlib.Path(work)
        archive = work / "upstream.zip"
        request = urllib.request.Request(UPSTREAM, headers={"User-Agent": "FUNK-release-builder"})
        with urllib.request.urlopen(request, timeout=120) as response, archive.open("wb") as out:
            shutil.copyfileobj(response, out)
        if sha256(archive) != UPSTREAM_SHA256:
            raise ValueError("Pinned upstream release SHA256 mismatch")
        staging = work / "upstream"
        staging.mkdir()
        extract_checked(archive, staging)
        candidates = [p.parent.parent for p in staging.rglob("launch-funk.ps1")
                      if p.parent.name.lower() == "bin"
                      and (p.parent / "larp.exe").is_file()
                      and (p.parent.parent / "options.ini").is_file()]
        if len(candidates) != 1:
            raise ValueError(f"Expected one upstream installation root, got {len(candidates)}")
        dest = work / NAME
        shutil.copytree(candidates[0], dest)
        # Do not silently redistribute vendor runtimes or executables other than our own.
        for f in dest.rglob("*"):
            if f.is_file() and f.suffix.lower() in {".dll", ".exe", ".asi", ".sys", ".msi"}:
                if f.relative_to(dest).as_posix().lower() != "bin/larp.exe":
                    raise ValueError(f"Unexpected binary in upstream package: {f.relative_to(dest)}")
        for f in ("game-dir.txt", "mfg-consent.txt", "SHA256SUMS.txt"):
            (dest / f).unlink(missing_ok=True)
        for folder in ("data", "cache", "logs", "mods"):
            d = dest / folder
            if d.is_dir():
                if any(p.is_file() for p in d.rglob("*")):
                    raise ValueError(f"Unexpected nonempty user-specific folder: {folder}")
                shutil.rmtree(d)
        shutil.copy2(exe, dest / "bin/larp.exe")
        for f in ("launch-funk.ps1", "fg-profile.ps1", "get-runtime.ps1"):
            shutil.copy2(root / "scripts" / f, dest / "bin" / f)
        shutil.copy2(root / "scripts/options.funk.ini", dest / "options.ini")
        for f in ("LICENSE", "CREDITS.md", "COPYRIGHT-GIMZZY.txt", "CHANGELOG-AMPERE.md", "README.md"):
            shutil.copy2(root / f, dest / f)
        shutil.copy2(root / "CHANGELOG-AMPERE.md", dest / "START-HERE.md")
        write_cmd(dest / "Play.cmd")
        write_cmd(dest / "Play-FSR-Safe.cmd", "-SafeFsr")
        write_cmd(dest / "Play-Manual.cmd", "-ManualFg")
        if not (dest / "setup-runtime.cmd").is_file():
            raise ValueError("Upstream runtime setup command is missing")
        if not (dest / "bin/shader-replace").is_dir():
            raise ValueError("Upstream shader replacement directory is missing")
        commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
        (dest / "BUILD-INFO.txt").write_text(
            f"FUNK RTX 20/30 Edition beta.1\nSource commit: {commit}\n"
            f"Source: https://github.com/JannikCrack/funk-larp/tree/{commit}\n"
            f"Build: cargo build --release -p larp\nUpstream package: {UPSTREAM}\n"
            f"Upstream SHA256: {UPSTREAM_SHA256}\n"
            "External mod: not bundled; optional pinned official v1.7.3 first-run download.\n",
            encoding="utf-8")
        files = sorted(p for p in dest.rglob("*") if p.is_file())
        (dest / "PACKAGE-SHA256SUMS.txt").write_text(
            "".join(f"{sha256(p)}  {p.relative_to(dest).as_posix()}\n" for p in files), encoding="utf-8")
        binary_zip = output / f"{NAME}-win64.zip"
        with zipfile.ZipFile(binary_zip, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as z:
            for p in sorted(dest.rglob("*")):
                if p.is_file():
                    z.write(p, f"{NAME}/{p.relative_to(dest).as_posix()}")
        with zipfile.ZipFile(binary_zip) as z:
            if z.testzip() is not None:
                raise ValueError("Package integrity test failed")
        source_zip = output / f"{NAME}-source.zip"
        subprocess.run(["git", "archive", "--format=zip", f"--prefix={NAME}-source/",
                        "-o", str(source_zip), commit], cwd=root, check=True)
        (output / "SHA256SUMS.txt").write_text(
            "".join(f"{sha256(p)}  {p.name}\n" for p in (binary_zip, source_zip)), encoding="utf-8")
        print(f"Packaged {commit}: {binary_zip.name}, {source_zip.name}")

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", type=pathlib.Path, required=True)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    args = parser.parse_args()
    package(args.exe, args.output, pathlib.Path(__file__).resolve().parents[1])
