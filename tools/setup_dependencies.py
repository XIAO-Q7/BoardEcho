#!/usr/bin/env python3
"""Prepare or verify the pinned CPU dependencies without changing global state."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
LOCK = Path(__file__).with_name("dependencies.lock.json")


class SetupError(Exception):
    pass


def run(*command, cwd=None, readonly=False, stdin=None):
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0", GIT_OPTIONAL_LOCKS="0")
    if readonly:
        env["GIT_NO_LAZY_FETCH"] = "1"
        env["GIT_ALLOW_PROTOCOL"] = ""
    result = subprocess.run(command, cwd=cwd, env=env, input=stdin, capture_output=True, timeout=180)
    if result.returncode:
        operation = command[3] if command[:2] == ("git", "-C") else command[0]
        raise SetupError(f"{operation} failed: {result.stderr.decode(errors='replace').strip()}")
    return result.stdout


def git(repo, *args, readonly=False, stdin=None):
    return run("git", "-C", str(repo), *args, readonly=readonly, stdin=stdin)


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load_lock():
    lock = json.loads(LOCK.read_text())
    if lock["schema"] != 1:
        raise SetupError("unsupported dependency lock schema")
    for dep in lock["dependencies"]:
        for patch in dep["patches"]:
            path = LOCK.parent / patch["path"]
            if sha256(path) != patch["sha256"]:
                raise SetupError(f"modified patch: {path}")
    return lock["dependencies"]


def selected_files(repo, dep):
    entries = git(repo, "ls-tree", "-rz", "--full-tree", dep["revision"],
                  "--", *dep["sparse_paths"], readonly=True)
    files = {}
    for entry in entries.split(b"\0"):
        if not entry:
            continue
        info, raw_path = entry.split(b"\t", 1)
        mode, kind, oid = info.decode().split()
        path = raw_path.decode()
        if dep["sparse_paths"] and not any(
            path == pattern or (pattern.endswith("/") and path.startswith(pattern))
            for pattern in dep["sparse_paths"]
        ):
            continue
        if kind != "blob" or mode not in ("100644", "100755"):
            raise SetupError(f"unsupported upstream file type: {path}")
        files[path] = (mode, oid)
    if not files:
        raise SetupError(f"empty source tree: {dep['name']}")
    return files


def check_tree(directory, files, overrides, *, repository=False):
    if directory.is_symlink() or not directory.is_dir():
        raise SetupError(f"dependencies not prepared: {directory}")
    for relative, (mode, oid) in files.items():
        path = directory / relative
        if path.is_symlink() or any(parent.is_symlink() for parent in path.parents):
            raise SetupError(f"symlink not permitted: {path}")
        if not path.is_file():
            raise SetupError(f"missing source: {path}")
        content = path.read_bytes()
        if relative in overrides:
            matches = hashlib.sha256(content).hexdigest() == overrides[relative]["sha256"]
        else:
            matches = hashlib.sha1(b"blob " + str(len(content)).encode() + b"\0" + content).hexdigest() == oid
        if not matches or bool(path.stat().st_mode & 0o111) != (mode == "100755"):
            raise SetupError(f"modified source: {path}")
    extras = []
    for root, directories, names in os.walk(directory):
        if repository and Path(root) == directory:
            ignored = {".git", "target"} if directory.name == "icicle-emu" else {".git"}
            directories[:] = [n for n in directories if n not in ignored]
        for name in directories:
            if (Path(root) / name).is_symlink():
                raise SetupError(f"symlink not permitted: {Path(root) / name}")
        extras.extend(str((Path(root) / name).relative_to(directory)) for name in names
                      if str((Path(root) / name).relative_to(directory)) not in files)
    if extras:
        raise SetupError(f"unexpected source in {directory}: {extras[0]}")


def check_checkout(repo, dep):
    if repo.is_symlink() or not (repo / ".git").is_dir() or (repo / ".git").is_symlink():
        raise SetupError(f"dependencies not prepared: {repo}")
    if (repo / ".git/objects/info/alternates").exists():
        raise SetupError(f"shared Git objects not permitted: {repo}")
    if git(repo, "rev-parse", "HEAD", readonly=True).decode().strip() != dep["revision"]:
        raise SetupError(f"wrong revision: {repo}")
    if git(repo, "diff", "--cached", "--name-only", readonly=True):
        raise SetupError(f"modified Git index: {repo}")
    files = selected_files(repo, dep)
    oids = sorted({oid for _, oid in files.values()})
    objects = git(repo, "cat-file", "--batch-check=%(objectname) %(objecttype)", readonly=True,
                  stdin="".join(oid + "\n" for oid in oids).encode()).decode().splitlines()
    for oid, result in zip(oids, objects, strict=True):
        if result != f"{oid} blob":
            raise SetupError(f"missing upstream blob {oid}: {repo}")
    overrides = dep["patched_files"] if dep["patch_target"] == "checkout" else {}
    check_tree(repo, files, overrides, repository=True)
    if dep["patch_target"] != "checkout":
        for path in files:
            expected = dep["patched_files"].get(logical_path(dep, path))
            if expected and sha256(repo / path) != expected["upstream_sha256"]:
                raise SetupError(f"modified upstream source: {repo / path}")
    return files


def remove_line_ranges(content, ranges, path):
    """Cut sorted, 1-based inclusive ranges from the hash-verified input bytes."""
    lines = content.splitlines(keepends=True)
    kept = []
    end = 0
    for first, last in ranges:
        if type(first) is not int or type(last) is not int or not end < first <= last <= len(lines):
            raise SetupError(f"invalid removal range: {path}")
        kept.extend(lines[end:first - 1])
        end = last
    kept.extend(lines[end:])
    return b"".join(kept)


def apply_patches(directory, dep):
    cuts = {}
    for relative, expected in dep["patched_files"].items():
        path = directory / relative
        content = path.read_bytes()
        if hashlib.sha256(content).hexdigest() != expected["upstream_sha256"]:
            raise SetupError(f"modified patch input: {path}")
        if "remove_line_ranges" in expected:
            # Remove code without redistributing its body in a patch or script.
            cuts[path] = remove_line_ranges(content, expected["remove_line_ranges"], path)
    for path, content in cuts.items():
        path.write_bytes(content)
    for patch in dep["patches"]:
        run("patch", "--batch", "--forward", "--fuzz=0", "-p1", "-i",
            str(LOCK.parent / patch["path"]), cwd=directory / patch.get("cwd", "."))


def legacy_profile(dep):
    """Recognize only the previous verified ARM-only layout."""
    legacy = dict(dep)
    roots = tuple(dep["derived_paths"])
    destinations = tuple(dep["derived_paths"].values())
    legacy["sparse_paths"] = [p for p in dep["sparse_paths"] if not p.startswith(roots)]
    legacy["patched_files"] = {p: v for p, v in dep["patched_files"].items()
                               if not p.startswith(destinations)}
    return legacy


def upgrade_sparse_checkout(repo, dep):
    if not dep.get("derived_paths"):
        return
    old = legacy_profile(dep)
    patterns = git(repo, "sparse-checkout", "list", readonly=True).decode().splitlines()
    if sorted(patterns) == sorted("/" + p for p in old["sparse_paths"]):
        check_checkout(repo, old)
        git(repo, "sparse-checkout", "set", "--no-cone", *("/" + p for p in dep["sparse_paths"]))


def prepare_checkout(destination, dep, cache_root):
    # Fetch objects, never copy a working tree, make alternates, or edit the cache.
    source = dep["url"]
    if cache_root is not None:
        cache = cache_root / dep["name"]
        git(cache, "cat-file", "-e", dep["revision"] + "^{commit}", readonly=True)
        source = str(cache.resolve())
    with tempfile.TemporaryDirectory(prefix=".dependency-", dir=destination.parent) as temp:
        repo = Path(temp) / dep["name"]
        run("git", "init", "--quiet", str(repo))
        git(repo, "remote", "add", "origin", source)
        git(repo, "config", "remote.origin.promisor", "true")
        git(repo, "config", "remote.origin.partialclonefilter", "blob:none")
        if cache_root is not None:
            # A partial cache may not have other Ghidra processors. Disable lazy fetch
            # in its upload-pack, so even missing objects cannot mutate the old repo.
            git(repo, "config", "remote.origin.uploadpack",
                "env GIT_NO_LAZY_FETCH=1 git -c uploadpack.allowFilter=true "
                "-c uploadpack.allowAnySHA1InWant=true upload-pack")
        git(repo, "fetch", "--quiet", "--no-tags", "--depth=1", "--filter=blob:none", "origin", dep["revision"])
        if dep["sparse_paths"]:
            git(repo, "sparse-checkout", "set", "--no-cone", *("/" + p for p in dep["sparse_paths"]))
        cache_transport = cache_root is not None
        try:
            git(repo, "checkout", "--quiet", "--detach", dep["revision"])
        except SetupError:
            if cache_root is None or not dep.get("derived_paths"):
                raise
            git(repo, "remote", "set-url", "origin", dep["url"])
            git(repo, "config", "--unset", "remote.origin.uploadpack")
            cache_transport = False
            git(repo, "checkout", "--quiet", "--detach", dep["revision"])
        git(repo, "remote", "set-url", "origin", dep["url"])
        if cache_transport:
            git(repo, "config", "--unset", "remote.origin.uploadpack")
        if dep["patch_target"] == "checkout":
            apply_patches(repo, dep)
        check_checkout(repo, dep)
        repo.rename(destination)


def logical_path(dep, path):
    for source, dest in dep.get("derived_paths", {}).items():
        if path.startswith(source):
            return dest + path[len(source):]
    return path


def derived_files(dep, files):
    mapped = {logical_path(dep, path): entry for path, entry in files.items()}
    if len(mapped) != len(files):
        raise SetupError("ambiguous dependency path mapping")
    return mapped


def prepare_derived(tools, dep, files):
    destination = tools / dep["patch_target"]
    upgrading = False
    if destination.exists() or destination.is_symlink():
        if dep.get("derived_paths") and all(not (destination / p).exists() for p in dep["derived_paths"].values()):
            old = legacy_profile(dep)
            check_tree(destination, selected_files(tools / dep["name"], old), old["patched_files"])
            upgrading = True
        else:
            check_tree(destination, derived_files(dep, files), dep["patched_files"])
            return
    with tempfile.TemporaryDirectory(prefix=".dependency-", dir=tools) as temp:
        derived = Path(temp) / dep["patch_target"]
        derived.mkdir()
        for relative in files:
            path = derived / logical_path(dep, relative)
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(tools / dep["name"] / relative, path)
        apply_patches(derived, dep)
        check_tree(derived, derived_files(dep, files), dep["patched_files"])
        if upgrading:
            for subtree in dep["derived_paths"].values():
                (derived / subtree).rename(destination / subtree)
        else:
            derived.rename(destination)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tools-dir", type=Path, default=ROOT / "tools")
    parser.add_argument("--cache-root", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    try:
        dependencies = load_lock()
        expected = [d['xtensa_manifest_sha256'] for d in dependencies if 'xtensa_manifest_sha256' in d]
        if expected != [LOCK.with_name('xtensa.sha256').read_text().strip()]:
            raise SetupError('Xtensa build digest does not match dependency lock')
        if args.tools_dir.is_symlink() or any(path.is_symlink() for path in args.tools_dir.parents):
            raise SetupError(f"symlink not permitted: {args.tools_dir}")
        if not args.check:
            args.tools_dir.mkdir(parents=True, exist_ok=True)
        for dep in dependencies:
            repo = args.tools_dir / dep["name"]
            if not args.check and not repo.exists() and not repo.is_symlink():
                prepare_checkout(repo, dep, args.cache_root)
            if not args.check:
                upgrade_sparse_checkout(repo, dep)
            files = check_checkout(repo, dep)
            if dep["patch_target"] != "checkout":
                if args.check:
                    check_tree(args.tools_dir / dep["patch_target"], derived_files(dep, files), dep["patched_files"])
                else:
                    prepare_derived(args.tools_dir, dep, files)
            if "xtensa_manifest_sha256" in dep:
                prefix = "Ghidra/Processors/xtensa/data/languages/"
                manifest = "".join(
                    f"{p.removeprefix('Ghidra/')}\0{sha256(args.tools_dir / dep['patch_target'] / p)}\n"
                    for p in sorted(derived_files(dep, files)) if p.startswith(prefix))
                digest = hashlib.sha256(manifest.encode()).hexdigest()
                if digest != dep["xtensa_manifest_sha256"]:
                    raise SetupError("Xtensa manifest digest mismatch")
                print(f"Xtensa language manifest: {digest}")
            print(f"{dep['name']}: {dep['revision']} verified ({len(files)} source files)")
        print("dependencies verified" if args.check else "dependencies ready")
    except (SetupError, OSError, ValueError, subprocess.TimeoutExpired) as error:
        print(f"dependency setup failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
