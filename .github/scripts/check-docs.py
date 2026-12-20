"""Validate changed Git blobs without following links or printing file contents."""

import re
import subprocess
import sys

INVISIBLE = re.compile(r"[\u202a-\u202e\u2066-\u2069\u200b-\u200d\u2060\ufeff]")
BINARY = re.compile(rb"[\x00-\x08\x0b\x0e-\x1f\x7f]")
HTTP = re.compile(r"http://", re.IGNORECASE)


def check_blob(mode, oid):
    if mode != b"100644":
        return "expected a regular non-executable file"
    data = subprocess.check_output(["git", "cat-file", "blob", oid])
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return "expected UTF-8 text"
    if BINARY.search(data):
        return "binary content"
    if INVISIBLE.search(text):
        return "bidi or zero-width character"
    if HTTP.search(text):
        return "insecure HTTP link"
    return None


def main(base):
    # With rename detection off, each raw record has exactly one NUL-delimited path.
    raw = subprocess.check_output([
        "git", "diff", "--raw", "--no-abbrev", "-z", "--no-renames",
        "--ignore-submodules=none", base, "HEAD", "--",
    ])
    fields = iter(raw.split(b"\0")[:-1])
    failed = False
    for header in fields:
        path = next(fields).decode("utf-8", errors="surrogateescape")
        _, mode, _, oid, status = header.split()
        if status == b"D":
            continue
        problem = check_blob(mode, oid)
        if INVISIBLE.search(path):
            problem = "bidi or zero-width character in path"
        if problem:
            print(f"Rejected {ascii(path)} ({problem})", file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
