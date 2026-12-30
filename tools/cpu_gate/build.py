# SPDX-License-Identifier: MIT
"""Build one committed guest benchmark against two local CPU toolkits."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tomllib


BUILD_TIMEOUT = 1800
CPU = "retroflux-cpu"
TOOLKIT = {CPU, "retroflux-cpu-macros"}


def _locked_dependencies(root: Path, *, patched: bool = False) -> list[dict]:
    packages = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    if patched:
        # Also rule out a second copy used only by the benchmark's dev dependencies.
        for name in TOOLKIT:
            sources = [p.get("source") for p in packages if p["name"] == name]
            if sources != [None]:
                raise ValueError(f"expected one local {name} in patched Cargo.lock")
    return [p for p in packages if p["name"] not in TOOLKIT]


def _check_production(tree: str, crates: Path) -> None:
    seen = set()
    for line in tree.splitlines():
        features, _, package = line.partition("\t")
        name = package.partition(" ")[0]
        if name not in TOOLKIT:
            continue
        if not package.removesuffix(" (*)").endswith(f"({crates / name})"):
            raise ValueError(f"production dependency did not use the requested {name} path")
        if name == CPU and "record" in features.split(","):
            raise ValueError("production build enables retroflux-cpu/record")
        seen.add(name)
    if seen != TOOLKIT:
        raise ValueError("missing CPU toolkit in production dependencies")


def _build(root: Path, toolkit: Path, target: Path) -> Path:
    path = root / "Cargo.toml"
    text = path.read_text(encoding="utf-8")
    manifest = tomllib.loads(text)
    try:
        dependency = manifest["workspace"]["dependencies"][CPU]
        if not isinstance(dependency, dict) or not dependency.get("git"):
            raise ValueError("expected a workspace retroflux-cpu Git dependency")
    except (KeyError, TypeError) as error:
        raise ValueError("expected a workspace retroflux-cpu Git dependency") from error
    crates = toolkit.resolve() / "crates"
    # A Cargo patch can lose to the locked stable version when the candidate
    # is a prerelease. Require a path in the disposable guest archive instead.
    local = {key: value for key, value in dependency.items()
             if key not in ('git', 'rev', 'branch', 'tag')}
    local['path'] = str(crates / CPU)
    fields = ', '.join(f'{k} = {json.dumps(v, ensure_ascii=False)}' for k, v in local.items())
    lines = text.splitlines(keepends=True)
    manifest['workspace']['dependencies'][CPU] = local
    for i, line in enumerate(lines):
        if line.partition('=')[0].strip().strip('\"\'') != CPU:
            continue
        # Accept only an edit whose parsed result changes the intended entry alone.
        candidate = ''.join([*lines[:i], f'{CPU} = {{ {fields} }}\n', *lines[i + 1:]])
        if tomllib.loads(candidate) == manifest:
            path.write_text(candidate, encoding='utf-8')
            break
    else:
        raise ValueError('expected an inline CPU workspace dependency')
    cargo = ["cargo", "--offline", "--quiet"]
    # The pinned Git recompiler depends on the same CPU package. Redirect
    # that edge too, without substituting the recompiler under test.
    if 'retroflux-recompiler' in manifest['workspace']['dependencies']:
        url = json.dumps(dependency['git'])
        source = json.dumps(local['path'], ensure_ascii=False)
        cargo.extend(['--config', f'patch.{url}.{CPU}.path={source}'])
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target))

    # Only this first resolution can change the archived lock. Examples use dev
    # dependencies (including record), so inspect the production workspace separately.
    locked = _locked_dependencies(root)
    tree = subprocess.check_output(
        [*cargo, "tree", "--workspace", "--edges", "normal,build", "--prefix", "none",
         "--format", "{f}\t{p}", "--color", "never"], cwd=root, env=env, text=True, timeout=BUILD_TIMEOUT,
    )
    _check_production(tree, crates)
    if _locked_dependencies(root, patched=True) != locked:
        raise ValueError("CPU patch changed locked non-toolkit dependencies")

    # PSX's regular bench boots a private disc. Never select it for synthetic runs.
    example = "cpu_bench" if manifest["package"]["name"] == "retroflux-psx" else "bench"
    subprocess.run([*cargo, "build", "--locked", "--release", "--example", example],
                   cwd=root, env=env, check=True, timeout=BUILD_TIMEOUT)
    binary = target / "release/examples" / (example + (".exe" if os.name == "nt" else ""))
    if not binary.is_file():
        raise ValueError("missing release bench executable")
    return binary


def extract_revision(repo: Path, revision: str, root: Path) -> None:
    """Extract regular files into a fresh directory, never through an archived link."""
    archive = root.with_suffix('.tar')
    subprocess.run(["git", "archive", "--format=tar", "--output", archive, revision],
                   cwd=repo, check=True, timeout=BUILD_TIMEOUT)
    with tarfile.open(archive) as tar:
        # In particular, never let a committed Cargo.lock symlink escape scratch.
        if any(not (m.isfile() or m.isdir()) or Path(m.name).is_absolute()
               or ".." in Path(m.name).parts for m in tar):
            raise ValueError("unsupported Git archive entry")
        tar.extraction_filter = getattr(tarfile, "data_filter", None)  # Added in 3.11.4.
        root.mkdir()
        tar.extractall(root)
    archive.unlink()


def build_pair(guest: Path, revision: str, base: Path, candidate: Path,
               scratch: Path) -> tuple[Path, Path]:
    """Build in a dedicated empty directory; never run Cargo in a checkout."""
    # Cargo package identities can depend on path. Even identical CPU sources
    # at two different paths changed LLVM layout and 68000 timings by ~6%.
    # Reuse the source locations, never the target directories or patched locks.
    source = scratch / 'source'
    kit = scratch / 'toolkit'
    binaries = []
    for label, toolkit in (('base', base), ('candidate', candidate)):
        extract_revision(guest, revision, source)
        kit.mkdir()
        shutil.copyfile(toolkit / 'Cargo.toml', kit / 'Cargo.toml')
        for name in TOOLKIT:
            shutil.copytree(toolkit / 'crates' / name, kit / 'crates' / name,
                            ignore=shutil.ignore_patterns('target'))
        binaries.append(_build(source, kit, scratch / f'target-{label}'))
        shutil.rmtree(source)
        shutil.rmtree(kit)
    return tuple(binaries)
