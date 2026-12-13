#!/usr/bin/env python3
"""Group G: prepare local data and verify snapshots. Only writes in a local test case.

Run the steps in docs/UI_PLAN_AFTER_BETA_114.md. Only an explicit before/after
argument is read as the remote destination. Self-test uses local temp files.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import tempfile

REMOTE_FILES = ("A.bin", "B.bin", "C.bin")
LOCAL = Path("Проект-2") / "РД"


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def save(path, data):
    with path.open("x", encoding="utf-8") as output:
        json.dump(data, output, ensure_ascii=False, indent=2)


def info(path):
    require(path.is_file() and not path.is_symlink(), f"not a regular file: {path.name}")
    start = path.stat()
    digest = hashlib.sha256()
    with path.open("rb") as src:
        for part in iter(lambda: src.read(1024 * 1024), b""):
            digest.update(part)
    end = path.stat()
    require((start.st_size, start.st_mtime_ns, start.st_ino) ==
            (end.st_size, end.st_mtime_ns, end.st_ino), f"changed while hashing: {path.name}")
    return dict(size=end.st_size, sha256=digest.hexdigest(),
                mtime_ns=end.st_mtime_ns, file_id=end.st_ino)


def local_case(root):
    require(not str(root.absolute()).startswith(("\\\\", "//")), "use a new local test folder")


def prepare(root, mib):
    local_case(root)
    require(1 <= mib <= 4096, "B size must be 1..4096 MiB")
    root.mkdir()  # Never reuse an existing case.
    for folder in ("SMB", "Local", "Return", LOCAL):
        (root / folder).mkdir(parents=True)
    (root / "Return/anchor.txt").write_text("keep focus here", encoding="ascii")
    manifest = {}
    for rel, n in [("SMB/A.bin", 1), ("SMB/B.bin", mib), ("SMB/C.bin", 2), ("Local/A.bin", mib)]:
        path = root / rel
        with path.open("xb") as dst:
            for block in range(n):
                # Distinct incompressible data, bounded memory even for a large B.
                dst.write(hashlib.shake_256(f"{rel}:{block}".encode()).digest(1024 * 1024))
        manifest[rel] = info(path)
    save(root / "source.json", manifest)


def check(root, remote, stage):
    local_case(root)
    require(remote.name == "РД" and remote.parent.name == "Проект-1", "expected Проект-1/РД")
    before = stage == "before"
    source = json.loads((root / "source.json").read_text(encoding="utf-8"))
    require(set(source) == {"SMB/" + n for n in REMOTE_FILES} | {"Local/A.bin"}, "invalid fixture")
    for rel, expected in source.items():
        require(info(root / rel) == expected, f"source changed: {rel}")
    # Omit share names from the JSON that might be attached to a test report.
    route = hashlib.sha256(str(remote.absolute()).casefold().encode()).hexdigest()
    evidence = dict(route=route)
    for label, folder, wanted in [("Local", root / LOCAL, {"A.bin"}),
                                  ("SMB", remote, {"A.bin"} if before else set(REMOTE_FILES))]:
        names = {p.name for p in folder.iterdir()}
        if before and label == "SMB":
            partials = {name for name in names if name.endswith(".fm-partial")}
            evidence["unfinished"] = sorted(partials)
            names -= partials  # Not completed files. None may remain at the final check.
        require(names == wanted, f"{label}: expected {sorted(wanted)}, found {sorted(names)}")
        evidence[label] = {}
        for name in sorted(wanted):
            actual = info(folder / name)
            expected = source[f"{label}/{name}"]
            require(all(actual[k] == expected[k] for k in ("size", "sha256")), f"{label}/{name}: bad bytes")
            evidence[label][name] = actual
    if not before:
        old = json.loads((root / "before.json").read_text(encoding="utf-8"))
        require(old["route"] == route, "destination changed")
        for label in ("SMB", "Local"):
            require(evidence[label]["A.bin"] == old[label]["A.bin"], f"{label}/A.bin was touched")
    save(root / f"{stage}.json", evidence)
    if evidence.get("unfinished"):
        print("Unfinished staging files recorded, not counted as complete:", len(evidence["unfinished"]))


def self_test():
    # Nothing on a network and no Papka process: validate only the checker.
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch) / "case"
        remote = Path(scratch) / "Проект-1/РД"
        remote.mkdir(parents=True)
        prepare(root, 1)
        shutil.copyfile(root / "SMB/A.bin", remote / "A.bin")
        shutil.copyfile(root / "Local/A.bin", root / LOCAL / "A.bin")

        def rejected(stage, reason):
            try:
                check(root, remote, stage)
            except ValueError as error:
                require(reason in str(error), f"wrong rejection: {error}")
            else:
                raise AssertionError(f"accepted invalid {stage} snapshot")

        (remote / "B.bin").write_bytes(b"partial")
        rejected("before", "B.bin")
        (remote / "B.bin").rename(remote / "temp.fm-partial")
        check(root, remote, "before")
        (remote / "temp.fm-partial").rename(remote / "B.bin")
        rejected("after", "C.bin")
        shutil.copyfile(root / "SMB/C.bin", remote / "C.bin")
        rejected("after", "bad bytes")
        shutil.copyfile(root / "SMB/B.bin", remote / "B.bin")
        shutil.copyfile(remote / "A.bin", remote / "A (2).bin")
        rejected("after", "A (2).bin")
        (remote / "A.bin").rename(root / "original-A.bin")
        (remote / "A (2).bin").rename(remote / "A.bin")
        os.utime(remote / "A.bin", (1_500_000_000, 1_500_000_000))
        rejected("after", "SMB/A.bin was touched")
        (remote / "A.bin").rename(root / "wrong-A.bin")
        (root / "original-A.bin").rename(remote / "A.bin")
        (root / LOCAL / "A.bin").rename(root / "local-A.bin")
        shutil.copyfile(root / "SMB/A.bin", root / LOCAL / "A.bin")
        rejected("after", "Local/A.bin: bad bytes")
        (root / LOCAL / "A.bin").rename(root / "wrong-local.bin")
        (root / "local-A.bin").rename(root / LOCAL / "A.bin")
        print("Local negative cases passed")
        check(root, remote, "after")
        print("Local snapshots passed; no SMB, application or focus test was run")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="stage", required=True)
    commands.add_parser("self-test")
    make = commands.add_parser("prepare")
    make.add_argument("root", type=Path)
    make.add_argument("--b-mib", type=int, default=256)
    for stage in ("before", "after"):
        read = commands.add_parser(stage)
        read.add_argument("root", type=Path)
        read.add_argument("remote", type=Path)
    args = parser.parse_args()
    try:
        if args.stage == "self-test":
            self_test()
        elif args.stage == "prepare":
            prepare(args.root, args.b_mib)
            print("Local fixture ready. No SMB folder created.")
        else:
            check(args.root, args.remote, args.stage)
            print(f"{args.stage}.json: file checks passed; review focus, report and operation history separately")
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
