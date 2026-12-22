"""The crates that run on Linux instead of the Mac. One list, one rule, used by the workflow and the guard test."""
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
LIST = ROOT / ".github" / "ci-portable-crates.txt"
# Anything Apple-specific. A listed crate would pass on Linux while its Mac code never ran.
APPLE = re.compile(r'target_os\s*=\s*"(macos|ios|tvos|watchos|visionos)"|target_vendor\s*=\s*"apple"|swift[-_]rs|kind\s*=\s*"framework"', re.I)


def listed(path=LIST):
    return [l.strip() for l in path.read_text().splitlines() if l.strip() and not l.startswith("#")]


def workspace_crates(root=ROOT):
    """name -> directory, for every member of the root workspace."""
    manifest = tomllib.loads((root / "Cargo.toml").read_text())
    found = {}
    for pattern in manifest["workspace"]["members"]:
        for cargo in sorted(root.glob(pattern + "/Cargo.toml")):
            found[tomllib.loads(cargo.read_text())["package"]["name"]] = cargo.parent
    return found


def problems(root=ROOT, path=LIST):
    names = listed(path)
    out = []
    if names != sorted(set(names)):
        out.append("the list must be sorted with no repeats")
    crates = workspace_crates(root)
    for name in names:
        if name not in crates:
            out.append(f"{name} is not a crate in the root workspace")
            continue
        for f in sorted(crates[name].rglob("*")):
            if f.is_file() and (f.suffix in (".rs", ".toml", ".swift") or f.name == "build.rs") and "target" not in f.parts:
                hit = APPLE.search(f.read_text(errors="ignore"))
                if hit:
                    out.append(f"{name} has Apple-only code ({hit.group(0)!r} in {f.relative_to(root)}); take it off the list")
                    break
    return out


if __name__ == "__main__":
    mode = sys.argv[1]
    if mode == "check":
        bad = problems()
        print("\n".join(bad) or "ok")
        sys.exit(1 if bad else 0)
    flag = {"exclude": "--exclude", "package": "-p"}[mode]
    print(" ".join(f"{flag} {n}" for n in listed()))
