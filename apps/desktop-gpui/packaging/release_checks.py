"""Release gates shared by the unsigned CI bundle and signed publishers."""

import hashlib
import json
import re
import sys
import urllib.request
from pathlib import Path

# Last release measured 51.3 MB. Allow 5% headroom and ratchet down as size work lands.
MAX_DMG_BYTES = 53_865_000


def check_size(dmg):
    size = dmg.stat().st_size
    print(f"DMG size {size:,} bytes (budget {MAX_DMG_BYTES:,})")
    if not dmg.is_file() or not 0 < size <= MAX_DMG_BYTES:
        raise ValueError("Missing, empty or oversized DMG")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def digest(stream):
    result = hashlib.sha256()
    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
        result.update(chunk)
    return result.digest()


def verify_download(url, local):
    with local.open("rb") as source:
        expected = digest(source)
    request = urllib.request.Request(url, headers={"User-Agent": "takeaway-release-check"})
    with urllib.request.build_opener(NoRedirect).open(request, timeout=60) as response:
        if response.status != 200 or digest(response) != expected:
            raise ValueError(f"Served {local.name} differs from the build")
    print(f"Verified {local.name}")


def verify_archives(directory, base, version, product):
    feed = json.loads((directory / "latest.json").read_bytes())
    if feed["version"] != version or not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError("Unexpected release version")
    if not base.startswith("https://"):
        raise ValueError("Downloads must use HTTPS")
    archives = {"darwin-aarch64": "gz", "darwin-aarch64-zst": "zst"}
    if feed["platforms"].keys() != archives.keys():
        raise ValueError("Unexpected update platforms")
    for key, suffix in archives.items():
        name = f"{product}.app.tar.{suffix}"
        url = f"{base.rstrip('/')}/releases/{version}/{name}"
        entry = feed["platforms"][key]
        if entry["url"] != url or not entry["signature"].strip():
            raise ValueError(f"Unexpected URL or missing signature for {key}")
        verify_download(url, directory / name)


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["size", path]:
            check_size(Path(path))
        case ["archives", directory, base, version, product]:
            verify_archives(Path(directory), base, version, product)
        case ["feed", directory, base]:
            verify_download(base.rstrip("/") + "/latest.json", Path(directory) / "latest.json")
        case _:
            sys.exit("Expected size DMG, archives DIR BASE VERSION PRODUCT or feed DIR BASE")
