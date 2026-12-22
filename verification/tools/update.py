"""Without flags, check the current proofs. Updates also compare Lean with Rust."""

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import generate
import snapshot

MIR_OUTPUTS = {
    "verification/Radio/Graphs.lean",
    "verification/Radio/Guards.lean",
    "verification/Radio/Tables.lean",
    "verification/inventory.tsv",
    "verification/guard-sites.json",
}
MIR_TOOLS = {"verification/tools/mir.sh", "verification/tools/extract.py"}


def needs_export(previous, current):
    # Reuse the compiler output only for proof and iPad front-end changes.
    for name in previous.keys() | current.keys():
        if previous.get(name) == current.get(name):
            continue
        if name.endswith(".rs") or name in MIR_OUTPUTS or name in MIR_TOOLS:
            return True
        if not name.startswith(("verification/", "ipad/")):
            return True
    return False


def run(*args, cwd=snapshot.here):
    subprocess.run(args, cwd=cwd, check=True)


def read_manifest():
    return snapshot.manifest.read_text() if snapshot.manifest.is_file() else None


def update(force):
    old = read_manifest()
    before = snapshot.fingerprints(allow_missing=True)
    if not force and old == snapshot.encode(before):
        run("bash", "check.sh")
        run("bash", "compare.sh")
        print("Verification is up to date")
        return
    export = force or old is None or needs_export(json.loads(old), before)
    (snapshot.here / "logs").mkdir(exist_ok=True)
    # Keep the candidate on the same file system so each replacement is atomic.
    with tempfile.TemporaryDirectory(dir=snapshot.here / "logs") as tmp:
        tree = Path(tmp)
        stage = tree / "verification"
        for name in before:
            dest = tree / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(snapshot.root / name, dest)

        if export:
            print("Exporting Rust compiler data for all targets")
            run("bash", "tools/mir.sh", snapshot.root, cwd=stage)
            run(sys.executable, "tools/extract.py", snapshot.root, cwd=stage)
        else:
            print("Reusing verified compiler data")
        generated = set(MIR_OUTPUTS)
        for path, content in generate.outputs(stage).items():
            path.write_text(content)
            generated.add(path.relative_to(tree).as_posix())

        candidate = before.copy()
        for name in generated:
            candidate[name] = hashlib.sha256((tree / name).read_bytes()).hexdigest()
        (stage / "inputs.json").write_text(snapshot.encode(candidate))
        # Lake validates its own cache. Copy it so a failed build cannot disturb
        # the working tree, and let --regenerate start from a clean build.
        cache = snapshot.here / ".lake/build"
        if cache.is_dir() and not force:
            shutil.copytree(cache, stage / ".lake/build")
        run("bash", "check.sh", cwd=stage)
        run("bash", "compare.sh", stage)

        if (
            before != snapshot.fingerprints(allow_missing=True)
            or old != read_manifest()
        ):
            raise SystemExit("Inputs changed during verification. Retry the update.")
        for name in sorted(generated):
            if before.get(name) != candidate[name]:
                (tree / name).replace(snapshot.root / name)
                print("Updated", name)
        if (stage / "inputs.json").read_text() != old:
            (stage / "inputs.json").replace(snapshot.manifest)
            print("Updated verification/inputs.json")
        else:
            print("Verification is up to date")


def main():
    parser = argparse.ArgumentParser(
        prog="bash verification/check.sh",
        usage="%(prog)s [--update | --regenerate]",
        description=__doc__,
        allow_abbrev=False,
    )
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument(
        "--update",
        action="store_true",
        help="regenerate changed inputs and check against Rust",
    )
    modes.add_argument(
        "--regenerate",
        action="store_true",
        help="force all Rust compiler exports and checks",
    )
    args = parser.parse_args()
    try:
        update(args.regenerate)
    except subprocess.CalledProcessError as exc:
        raise SystemExit(exc.returncode) from exc
    except (OSError, ValueError) as exc:
        raise SystemExit(f"Cannot update verification: {exc}") from exc


if __name__ == "__main__":
    main()
