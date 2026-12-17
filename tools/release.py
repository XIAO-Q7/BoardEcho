"""Assemble reviewed BoardEcho outputs; never publish or change Git state."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
PRODUCT_VERSION = json.loads((ROOT / 'package.json').read_bytes())['version']
NUM = r'(?:0|[1-9]\d*)'
VERSION = rf'{NUM}\.{NUM}\.{NUM}(?:-(?:alpha|beta|rc)\.[1-9]\d*)?'
PLATFORMS = {('linux', 'x86_64'): 'Linux-x64', ('linux', 'aarch64'): 'Linux-arm64',
             ('darwin', 'arm64'): 'macOS-arm64', ('win32', 'amd64'): 'Windows-x64'}
PORTABLE = ['Web.zip', 'VSCode.vsix', 'Part-SDK.zip', 'Tool-SDK.zip', 'Examples.zip']


def git(*args, cwd=ROOT):
    return sp.check_output(['git', *args], cwd=cwd).decode().strip()


def require(condition, why):
    if not condition:
        raise ValueError(why)


def notes(tag, version, log):
    require(re.fullmatch('v' + VERSION, tag) and tag == 'v' + version and version != '0.0.0',
            'Tag and approved product version must match')
    headers = list(re.finditer(r'^## (?:\[(' + VERSION + r')\]\([^\n]+?\)|(' + VERSION + r'))(?=\s|$)', log, re.M))
    require(headers and (headers[0][1] or headers[0][2]) == version, 'Missing current changelog section')
    end = headers[1].start() if len(headers) > 1 else len(log)
    text = log[headers[0].start():end].strip()
    require(re.search(r'^[*-] \S', text, re.M), 'No release entries')
    return text + '\n'


def platform_id(system, arch):
    target = PLATFORMS.get((system, arch.lower()))
    require(target is not None, f'Unsupported platform {system}/{arch}')
    return target


def digest(p):
    with p.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def sums(folder, expected):
    files = list(folder.iterdir())
    require(all(p.is_file() and not p.is_symlink() and p.stat().st_size for p in files), 'Invalid asset')
    require({p.name for p in files} - {'SHA256SUMS'} == expected, 'Unexpected or missing release asset')
    return ''.join(f'{digest(folder/name)}  {name}\n' for name in sorted(expected))


def seal(folder, expected):
    data = sums(folder, expected)
    (folder / 'SHA256SUMS').write_text(data, encoding='utf8', newline='\n')


def check(folder, expected):
    require(sums(folder, expected) == (folder / 'SHA256SUMS').read_text('utf8'), 'Digest mismatch')


def name_for(target):
    return target + ('.zip' if target == 'Windows-x64' else '.tar.gz')


def assets(label, targets):
    return {'CHANGELOG.md', 'RELEASE_NOTES.md'} | {
        f'BoardEcho-{label}-{suffix}' for suffix in PORTABLE + [name_for(t) for t in targets]}


def identity(tag):
    sha = git('rev-parse', 'HEAD')
    require(not git('status', '--porcelain', '-uall'), 'Packaging requires a clean checkout')
    log = (ROOT / 'CHANGELOG.md').read_text('utf8')
    if not tag:
        return f'v{PRODUCT_VERSION}-preview-{sha[:12]}', f'BoardEcho {PRODUCT_VERSION} preview `{sha}` · not a release.\n'
    require(tag == 'v' + PRODUCT_VERSION, 'Product version mismatch')
    text = notes(tag, (ROOT / 'version.txt').read_text('utf8').strip(), log)
    require(git('rev-parse', f'refs/tags/{tag}^{{commit}}') == sha, 'Wrong tag target')
    require(git('merge-base', 'origin/main', sha) == sha, 'Tag not on main')
    require(git('diff', '--name-only', 'HEAD^1', 'HEAD', '--', 'version.txt') == 'version.txt',
            'Tag the exact version change, not a later commit')
    return tag, text + '\nCommit: `' + sha + '`\n'


def copy(src, dst):
    require(src.is_file() and src.resolve() == src.absolute(), f'Missing or indirect input: {src}')
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)
    dst.chmod(0o755 if src.stat().st_mode & 0o111 else 0o644)


def tracked(src, dest, *paths):
    names = git('ls-files', '-z', '--', *paths, cwd=src).strip('\0').split('\0')
    require(names and all(names), 'Empty source selection')
    for name in names:
        require(not any(s.startswith('.') for s in Path(name).parts) and not name.endswith(('.key', '.pem', '.pfx')),
                f'Unexpected input: {name}')
        copy(src / name, dest / name)


def tree(src, dst, patterns):
    require(src.is_dir() and src.resolve() == src.absolute(), f'Invalid input tree: {src}')
    for pattern in patterns:
        for p in sorted(src.glob(pattern)):
            if not p.is_dir():
                rel = p.relative_to(src)
                require(not any(s.startswith('.') for s in rel.parts), f'Unexpected hidden file: {rel}')
                copy(p, dst / rel)


def archive(root, path):
    paths = sorted(p for p in root.rglob('*') if p.is_file())
    require(paths and all(not p.is_symlink() for p in paths), 'Empty or indirect package')
    if path.suffix == '.zip':
        with zipfile.ZipFile(path, 'x', zipfile.ZIP_DEFLATED) as out:
            for p in paths:
                out.write(p, p.relative_to(root).as_posix())
    else:
        with tarfile.open(path, 'x:gz') as out:
            out.add(root, arcname='BoardEcho')


def web(root):
    src = ROOT / 'packages/web-app/dist'
    tree(src, root, ['index.html', 'assets/*.js', 'assets/*.css', 'assets/*.wasm', 'assets/*.svg',
                     'assets/*.woff*', 'notices/*', 'samples/*.elf', 'samples/*.circuit.json',
                     'kernel/*.json', 'kernel/core.wasm', 'kernel/notices/*'])
    original = {p.relative_to(src) for p in src.rglob('*') if p.is_file()}
    included = {p.relative_to(root) for p in root.rglob('*') if p.is_file()}
    require(included == original, f'Unreviewed web output: {original - included}')
    meta = json.loads((root / 'kernel/kernel-manifest.json').read_bytes())
    require(meta['commit'] == git('rev-parse', 'HEAD'), 'Build the kernel from this clean revision first')
    require(meta.get('product_version') == PRODUCT_VERSION, 'Build the matching kernel version')
    for file, detail in meta['files'].items():
        require(digest(root / 'kernel' / file) == detail['sha256'], 'Stale kernel resource')


def product_licences(dest):
    for name in ('LICENSE', 'LICENSE-DOCS.txt', 'LICENSING.md', 'NOTICE'):
        copy(ROOT / name, dest / name)


def portable(out, label, text):
    prefix = f'BoardEcho-{label}-'
    with tempfile.TemporaryDirectory() as td:
        stage = Path(td).resolve()
        web(stage / 'web')
        product_licences(stage / 'web')
        (stage / 'web/VERSION').write_text(PRODUCT_VERSION + '\n', encoding='utf8')
        archive(stage / 'web', out / (prefix + 'Web.zip'))
        for group in ['Part-SDK', 'Tool-SDK', 'Examples']:
            dest = stage / group
            product_licences(dest)
            tracked(ROOT, dest, 'LICENSE.engine')
            (dest / 'VERSION').write_text(PRODUCT_VERSION + '\n', encoding='utf8')
            if group == 'Part-SDK':
                tracked(ROOT, dest, 'part-sdk')
                tree(ROOT / 'part-sdk', dest / 'part-sdk', ['encoder/*.part.wasm', 'devices/*.part.wasm',
                                                           'encoder/decoder.elf', 'devices/lcd1602.elf'])
            elif group == 'Tool-SDK':
                tracked(ROOT, dest, 'docs/tool-plugins.md', 'docs/logic-analyzer.md', 'docs/faults-and-uart.md', 'examples/plugins')
                tree(ROOT / 'packages/protocol/dist', dest / 'types', ['*.d.ts'])
                copy(ROOT / 'packages/workbench-ui/src/plugins/logic-analyzer.mjs', dest / 'examples/plugins/logic-analyzer.mjs')
                (dest / 'tsconfig.json').write_text(json.dumps({'compilerOptions': {
                    'target': 'ES2022', 'module': 'NodeNext', 'allowJs': True, 'checkJs': True, 'strict': True,
                    'noEmit': True, 'types': [], 'paths': {'@boardecho/protocol': ['./types/index.d.ts']}},
                    'include': ['examples/plugins/*.mjs']}, indent=2), encoding='utf8')
            else:
                tracked(ROOT, dest, 'examples')
                for cfg in (dest / 'examples').glob('*/boardecho.json'):
                    rel = cfg.parent.relative_to(dest) / (cfg.parent.name + '.elf')
                    copy(ROOT / rel, dest / rel)
                for rel in ['examples/parts/pulse_counter.part.wasm', 'examples/extensions-pulse-counter/pulse_counter.part.wasm']:
                    copy(ROOT / rel, dest / rel)
                tracked(ROOT, dest, 'part-sdk/include', 'part-sdk/build.sh', 'part-sdk/LICENSE.headers')
                tree(ROOT / 'packages/web-app/public/samples', dest / 'packages/web-app/public/samples', ['*.elf', '*.circuit.json'])
            archive(dest, out / (prefix + group + '.zip'))
        vsix = out / (prefix + 'VSCode.vsix')
        cmd = [str(ROOT / 'node_modules/.bin/vsce'), 'package', '--no-dependencies', '--no-rewrite-relative-links',
               '--allow-missing-repository', '-o', str(vsix)]
        if '-beta.' in label or '-alpha.' in label or '-rc.' in label:
            cmd.append('--pre-release')
        sp.run(cmd, cwd=ROOT / 'packages/vscode-ext', check=True)
        with zipfile.ZipFile(vsix) as z:
            require(z.read('extension/dist/kernel/core.wasm') == (stage / 'web/kernel/core.wasm').read_bytes(), 'VSIX engine mismatch')
            require('extension/dist/extension.js' in z.namelist(), 'VSIX missing extension')
            require(b'Services.Content.License' in z.read('extension.vsixmanifest'), 'VSIX licence not declared')
            for name in ('LICENSE', 'LICENSE-DOCS.txt', 'LICENSING.md', 'NOTICE'):
                require(z.read('extension/dist/notices/' + name) == (ROOT / name).read_bytes(), 'VSIX stale licence')
    copy(ROOT / 'CHANGELOG.md', out / 'CHANGELOG.md')
    (out / 'RELEASE_NOTES.md').write_text(text, encoding='utf8', newline='\n')


def build_inputs(path):
    # Transfer only checked, patched, platform-independent build sources, never .git or caches.
    import setup_dependencies
    sp.run([sys.executable, 'tools/setup_dependencies.py', '--check'], cwd=ROOT, check=True)
    locked = {d['name']: d for d in setup_dependencies.load_lock()}
    with tarfile.open(path, 'x:gz') as out:
        for dep in ('icicle-emu', 'softfloat-3'):
            src = ROOT / 'tools' / dep
            for entry in setup_dependencies.selected_files(src, locked[dep]):
                p = src / entry
                require(p.is_file() and not p.is_symlink(), 'Invalid upstream input')
                out.add(p, arcname=p.relative_to(ROOT).as_posix(), recursive=False)


def common_runtime(dest):
    product_licences(dest)
    web(dest / 'packages/web-app/dist')
    shutil.copytree(dest / 'packages/web-app/dist/kernel', dest / 'vendor/kernel')
    tracked(ROOT, dest, 'LICENSE.engine', 'tools/experiment.mjs', 'tools/mcp*.mjs', 'examples/automation',
            'examples/mcp', 'examples/esp32s3-ram-gpio-uart/circuit.json', 'docs/automation.md', 'docs/mcp.md')
    tree(ROOT / 'packages/web-app/public/samples', dest / 'packages/web-app/public/samples', ['*.elf'])
    for pkg in ('local-bridge', 'protocol'):
        folder = Path('packages') / pkg
        copy(ROOT / folder / 'package.json', dest / folder / 'package.json')
        tree(ROOT / folder / 'dist', dest / folder / 'dist', ['*.js'])
    # npm workspace links don't survive a portable ZIP. Forward imports to the single dist tree.
    shim = dest / 'node_modules/@boardecho/protocol'
    shim.mkdir(parents=True)
    exports = json.loads((dest / 'packages/protocol/package.json').read_bytes())['exports']
    for path in exports.values():
        mod = Path(path).name
        (shim / mod).write_text(f"export * from '../../../packages/protocol/dist/{mod}';\n", encoding='utf8')
    (shim / 'package.json').write_text(json.dumps({'type': 'module', 'exports': {k: './' + Path(v).name for k, v in exports.items()}}), encoding='utf8')
    for pkg, patterns in [('ws', ['lib/*.js', 'wrapper.mjs', 'index.js']), ('@bjorn3/browser_wasi_shim', ['dist/*.js'])]:
        folder = Path('node_modules') / pkg
        tree(ROOT / folder, dest / folder, [*patterns, 'LICENSE*', 'package.json'])
    (dest / 'package.json').write_text(json.dumps({'type':'module','private':True,'version':PRODUCT_VERSION}) + '\n', encoding='utf8')


def write_native_licence(out, name, version, expression, files):
    # Some crates omit the workspace licence from the published crate.
    # Only use the exact upstream revisions audited in tools/licenses/README.md.
    print(name, version, expression, file=out)
    if not files:
        sources = {
            'wasmi.txt': {'2.0.6': {'wasmi', 'wasmi_collections', 'wasmi_core', 'wasmi_ir'}},
            'wasm-tools.txt': {'0.228.0': {'wasmparser'}},
            'wasmtime.txt': {
                '0.129.2': {'cranelift-assembler-x64', 'cranelift-bitset'},
                '42.0.2': {'wasmtime-internal-core', 'wasmtime-internal-jit-icache-coherence'},
                '34.0.2': {'wasmtime-jit-debug', 'wasmtime-versioned-export-macros'},
            },
        }
        files = [ROOT / 'tools/licenses' / f for f, by_version in sources.items()
                 if name in by_version.get(version, set())]
        require(len(files) == 1 and 'Apache-2.0' in (expression or ''),
                f'Missing licence for {name} {version}; review the locked source')
    for path in files:
        text = path.read_text(encoding='utf8')
        require(bool(text.strip()), f'Empty licence for {name} {version}')
        print(text, file=out)


def native_notices(dest):
    info = sp.check_output(['rustc', '-vV'], text=True)
    sysroot = Path(sp.check_output(['rustc', '--print', 'sysroot'], text=True).strip())
    copy(sysroot / 'share/doc/rust/COPYRIGHT-library.html', dest / 'Native-Rust-stdlib.html.txt')
    copy(ROOT / 'tools/licenses/Rust-runtime.txt', dest / 'Native-Rust-runtime.txt')
    host = next(line.split()[1] for line in info.splitlines() if line.startswith('host:'))
    args = ['--locked', '--offline', '--features', 'native-host']
    graph = sp.check_output(['cargo', 'tree', *args, '--target', host, '-p', 'boardecho-runtime', '--edges', 'normal',
                             '--prefix', 'none', '--format', '{p}'], text=True)
    versions = {tuple(line.split()[:2]) for line in graph.splitlines()}
    meta = json.loads(sp.check_output(['cargo', 'metadata', *args, '--format-version', '1', '--filter-platform', host]))
    with (dest / 'Native-dependencies.txt').open('w', encoding='utf8') as f:
        for pkg in meta['packages']:
            if not pkg['source'] or (pkg['name'], 'v' + pkg['version']) not in versions:
                continue
            files = [p for p in sorted(Path(pkg['manifest_path']).parent.iterdir())
                     if p.is_file() and re.match(r'^(licen[cs]e|copying|notice)([._-]|$)', p.name, re.I)]
            if pkg.get('license_file') and Path(pkg['license_file']) not in files:
                files.append(Path(pkg['license_file']))
            write_native_licence(f, pkg['name'], pkg['version'], pkg['license'], files)


def native(dest, label, target, binary):
    require(platform_id(sys.platform, platform.machine()) == target, 'Runner/target mismatch')
    binary_bytes = binary.read_bytes()
    for prefix in (Path.home(), ROOT):
        require(str(prefix).encode() not in binary_bytes and prefix.as_posix().encode() not in binary_bytes,
                'Native build contains local paths; rebuild with path remapping')
    node = Path(sp.check_output(['node', '-p', 'process.execPath'], text=True).strip()).resolve()
    require(sp.check_output([node, '-p', 'process.versions.node.split(".")[0]'], text=True).strip() == '24', 'Expected Node 24')
    windows = target == 'Windows-x64'
    suffix = '.exe' if windows else ''
    copy(node, dest / 'bin' / ('node' + suffix))
    license_file = next((base / 'LICENSE' for base in (node.parent, node.parent.parent) if (base / 'LICENSE').is_file()), None)
    require(license_file is not None, 'Missing Node distribution license')
    copy(license_file, dest / 'Node-LICENSE.txt')
    copy(binary, dest / 'bin' / ('boardecho-board' + suffix))
    native_notices(dest)
    (dest / 'VERSION').write_text(f'{PRODUCT_VERSION}\n{git("rev-parse", "HEAD")}\n{label}\n', encoding='utf8')
    if windows:
        launcher = '@echo off\r\ncd /d "%~dp0" || exit /b 1\r\nbin\\node.exe packages\\local-bridge\\dist\\cli.js --no-gdb --board-bin bin\\boardecho-board.exe --workspace workspace %*\r\n'
        (dest / 'BoardEcho.cmd').write_bytes(launcher.encode())
    else:
        start = dest / 'BoardEcho'
        start.write_text('#!/bin/sh\nset -eu\ncd "$(dirname "$0")"\nexec ./bin/node packages/local-bridge/dist/cli.js --no-gdb --board-bin ./bin/boardecho-board --workspace workspace "$@"\n', encoding='utf8')
        start.chmod(0o755)
    (dest / 'workspace').mkdir()
    (dest / 'workspace/README.txt').write_text('BoardEcho local workspace. Only use trusted projects.\n', encoding='utf8')
    copy(ROOT / 'docs/portable.md', dest / 'README.md')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('action', choices=['portable', 'native', 'finish', 'check', 'label', 'platform'])
    ap.add_argument('--out', type=Path, default=ROOT / 'dist/release')
    ap.add_argument('--tag', default='')
    ap.add_argument('--binary', type=Path)
    ap.add_argument('--target', choices=PLATFORMS.values())
    ap.add_argument('--transfer', type=Path)
    ap.add_argument('--all', action='store_true')
    args = ap.parse_args()
    os.chdir(ROOT)
    label, text = identity(args.tag)
    if args.action == 'label':
        print(label)
        return
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if args.action == 'portable':
        require(not any(out.iterdir()), 'Choose a new, empty output directory')
        portable(out, label, text)
        if args.transfer:
            args.transfer.mkdir(parents=True, exist_ok=False)
            build_inputs(args.transfer / 'sources.tar.gz')
            with tempfile.TemporaryDirectory() as td:
                common_runtime(Path(td).resolve())
                archive(Path(td), args.transfer / 'runtime.zip')
            seal(args.transfer, {'sources.tar.gz', 'runtime.zip'})
    elif args.action in ('native', 'platform'):
        if args.action == 'platform':
            require(args.transfer and args.target, 'Missing build inputs')
            check(args.transfer, {'sources.tar.gz', 'runtime.zip'})
            for dep in ('icicle-emu', 'softfloat-3'):
                require(not (ROOT / 'tools' / dep).exists(), 'Use a new platform checkout')
            with tarfile.open(args.transfer / 'sources.tar.gz') as sources:
                for entry in sources:
                    require(entry.isfile() and entry.name.startswith(('tools/icicle-emu/', 'tools/softfloat-3/'))
                            and '..' not in entry.name and '\\' not in entry.name, 'Unexpected build input')
                sources.extractall(ROOT, filter='data')
            build = dict(os.environ)
            build['CARGO_ENCODED_RUSTFLAGS'] = '\x1f'.join(
                f'--remap-path-prefix={p}={alias}' for p, alias in [
                    (Path.home(), '/build'), (Path(build.get('CARGO_HOME', Path.home() / '.cargo')), '/cargo'),
                    (ROOT, '/src')])
            if sys.platform == 'win32':
                build['CC'] = 'clang-cl'
                build['CARGO_ENCODED_RUSTFLAGS'] += '\x1f-Clink-arg=/STACK:16777216'
            build['CARGO_TARGET_DIR'] = str(ROOT / 'target')
            sp.run(['cargo', 'build', '--release', '--locked', '-p', 'boardecho-runtime',
                    '--features', 'native-host', '--bin', 'boardecho-board'], env=build, check=True)
            args.binary = ROOT / 'target/release' / ('boardecho-board.exe' if sys.platform == 'win32' else 'boardecho-board')
        require(args.target and args.binary, 'Specify a runner and executable')
        with tempfile.TemporaryDirectory() as td:
            dest = Path(td).resolve()
            if args.transfer:
                check(args.transfer, {'sources.tar.gz', 'runtime.zip'})
                with zipfile.ZipFile(args.transfer / 'runtime.zip') as z:
                    z.extractall(dest)
            else:
                common_runtime(dest)
            meta = json.loads((dest / 'vendor/kernel/kernel-manifest.json').read_bytes())
            require(meta['commit'] == git('rev-parse', 'HEAD'), 'Different source commits')
            native(dest, label, args.target, args.binary.resolve())
            archive(dest, out / f'BoardEcho-{label}-{name_for(args.target)}')
    else:
        require(not args.tag or args.all, 'Tagged builds require all targets')
        require(args.all or args.target, 'Specify --all or --target')
        expected = assets(label, PLATFORMS.values() if args.all else [args.target])
        require((out / 'RELEASE_NOTES.md').read_text('utf8') == text, 'Unexpected release notes')
        require((out / 'CHANGELOG.md').read_bytes() == (ROOT / 'CHANGELOG.md').read_bytes(), 'Unexpected changelog')
        if args.action == 'finish':
            seal(out, expected)
        check(out, expected)
        print('Verified', label, len(expected), 'files')


if __name__ == '__main__':
    main()
