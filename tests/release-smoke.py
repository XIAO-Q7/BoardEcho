"""Smoke-test the real archives outside the source tree and the npm workspace."""
import argparse
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]


def run(argv, **kw):
    sp.run(argv, check=True, timeout=120, **kw)


def portable(folder, work):
    for name in ('Web', 'Tool-SDK', 'Examples', 'Part-SDK'):
        path, = folder.glob(f'BoardEcho-*-{name}.zip')
        with zipfile.ZipFile(path) as archive:
            archive.extractall(work / name)
            check_licences(work / name)
            if archive.read('VERSION').decode().strip() != json.loads((ROOT / 'package.json').read_bytes())['version']:
                raise ValueError(f'Wrong version in {name}')
    run(['node', 'tests/first-lab.mjs'], cwd=ROOT,
        env={**os.environ, 'BOARDECHO_TEST_WEB': str(work / 'Web')})
    run(['node', 'node_modules/typescript/bin/tsc', '-p', work / 'Tool-SDK'], cwd=ROOT)
    run(['sh', 'part-sdk/build.sh', 'part-sdk/encoder/quadrature.c', 'probe.part.wasm'], cwd=work / 'Part-SDK')
    if (work / 'Part-SDK/probe.part.wasm').read_bytes() != (work / 'Part-SDK/part-sdk/encoder/quadrature.part.wasm').read_bytes():
        raise ValueError('Rebuilt SDK module differs')
    examples = work / 'Examples/examples'
    for cfg in examples.glob('*/boardecho.json'):
        firmware = cfg.parent / json.loads(cfg.read_bytes())['firmwarePath']
        if not firmware.read_bytes().startswith(b'\x7fELF'):
            raise ValueError(f'Missing ELF in {cfg.parent.name}')
    run(['make', 'clean', 'all', 'CC=arm-none-eabi-gcc'], cwd=examples / 'f429-button-led-uart')
    print('PASS extracted Web, types, example firmware and external part SDK')


def check_licences(folder):
    for name in ('LICENSE', 'LICENSE-DOCS.txt', 'LICENSING.md', 'NOTICE'):
        if (folder / name).read_bytes() != (ROOT / name).read_bytes():
            raise ValueError(f'Incorrect or missing notice: {name}')


def native(folder, target, work):
    windows = sys.platform == 'win32'
    ext = '.exe' if windows else ''
    if windows:
        file, = folder.glob(f'BoardEcho-*-{target}.zip')
        with zipfile.ZipFile(file) as z:
            z.extractall(work)
    else:
        file, = folder.glob(f'BoardEcho-*-{target}.tar.gz')
        with tarfile.open(file) as tar:
            tar.extractall(work, filter='data')
        work = work / 'BoardEcho'
    check_licences(work)
    product = json.loads((ROOT / 'package.json').read_bytes())['version']
    if (work / 'VERSION').read_text('utf8').splitlines()[0] != product or json.loads((work / 'package.json').read_bytes())['version'] != product:
        raise ValueError('Wrong portable product version')
    node = work / 'bin' / ('node' + ext)
    board = work / 'bin' / ('boardecho-board' + ext)
    run([node, ROOT / 'tests/portable-bridge.mjs'], cwd=work)
    for case, image, expected in [('button', 'f429-button-led-uart', 'passed'), ('wiring', 'f429-noop', 'failed'),
                                   ('u585', 'u585-button-led-uart', 'passed'), ('s3', 'esp32s3-ram-gpio-uart', 'passed')]:
        digests = []
        for engine in ['wasm', 'native']:
            cmd = [node, 'tools/experiment.mjs', f'examples/automation/{case}.json',
                   '--firmware', f'packages/web-app/public/samples/{image}.elf']
            if case == 's3':
                cmd += ['--circuit', f'examples/{image}/circuit.json']
            if engine == 'native':
                cmd += ['--native', board]
            proc = sp.run(cmd, cwd=work, stdout=sp.PIPE, timeout=60)
            data = json.loads(proc.stdout)
            if proc.returncode != int(expected == 'failed') or data.get('status') != expected or data.get('backend') != engine:
                failure = data.get('failure') or {}
                message = failure.get('message') or data.get('message', '')
                raise ValueError(f'{engine} {case}: unexpected result {data.get("status")} ({message[:300]})')
            digests.append(data['digest'])
        if digests[0] != digests[1]:
            raise ValueError(f'{target}: {case} cross-engine mismatch')
        print(f'PASS {target} {case}: {expected}, matching Native/WASM result')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('folder', type=Path)
    parser.add_argument('--target')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='BoardEcho smoke ') as d:
        if args.target:
            native(args.folder.resolve(), args.target, Path(d))
        else:
            portable(args.folder.resolve(), Path(d))
