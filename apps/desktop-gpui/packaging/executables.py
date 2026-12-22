"""Copies executables into a package and removes symbol names from the macOS ones."""

import os
import shutil
import subprocess
import sys
from pathlib import Path

def copy_executable(src: Path, dst: Path):
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)
    if os.name != "nt":
        dst.chmod(dst.stat().st_mode | 0o755)


# A stripped Mach-O keeps its dynamic symbols; anything above this is still carrying
# static or debug symbols into the package.
STRIP_SYMBOL_LIMIT = 50_000
MACHO_MAGIC = {
    bytes.fromhex("cffaedfe"),  # 64-bit little-endian
    bytes.fromhex("cefaedfe"),  # 32-bit little-endian
    bytes.fromhex("feedfacf"),  # 64-bit big-endian
    bytes.fromhex("feedface"),  # 32-bit big-endian
    bytes.fromhex("cafebabe"),  # universal
    bytes.fromhex("bebafeca"),
    bytes.fromhex("cafebabf"),  # universal, 64-bit
    bytes.fromhex("bfbafeca"),
}


def is_macho(path: Path) -> bool:
    with path.open("rb") as handle:
        return handle.read(4) in MACHO_MAGIC


def symbol_count(path: Path) -> int:
    nm = shutil.which("nm")
    if nm is None:
        sys.exit("nm is required to inspect bundled executables")
    result = subprocess.run(
        [nm, "-U", str(path)], capture_output=True, text=True
    )
    count = len(result.stdout.splitlines())
    if result.returncode != 0 and count == 0 and "no symbols" not in result.stderr.lower():
        sys.exit(f"nm failed on {path}: {result.stderr.strip()}")
    return count


def strip_symbols(path: Path):
    """Strips a bundled executable copy before it is signed.

    Only the copy inside the app is touched: the dSYM and crash symbolication come
    from the unstripped binary the package was built from.
    """
    if not is_macho(path):
        return
    before = symbol_count(path)
    if before == 0:
        return
    strip = shutil.which("strip")
    if strip is None:
        sys.exit("strip is required to package macOS executables")
    result = subprocess.run([strip, str(path)], capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"strip failed on {path}: {result.stderr.strip()}")
    after = symbol_count(path)
    if after > STRIP_SYMBOL_LIMIT:
        sys.exit(
            f"{path} still has {after} symbols after strip; the limit is "
            f"{STRIP_SYMBOL_LIMIT}"
        )
    print(f"Stripped {path.name}: {before} -> {after} symbols")


def strip_all(*executables):
    for executable in executables:
        if executable is not None:
            strip_symbols(executable)
