"""Import local Sky resource files into an isolated editor asset set."""
import argparse
from hashlib import sha256
import json
import re
import shutil
import stat
import subprocess
import sys
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import BadZipFile, ZipFile

MAX_MEMBER = 512 << 20
MAX_TOTAL = 4 << 30
SAFE_PART = re.compile(r'[\w .()+,@&!\x27%-]+', re.UNICODE)
RESOURCE_EXT = {'.mesh', '.animpack', '.meshes', '.vol', '.ktx', '.pvr', '.png', '.lua', '.bin', '.ref', '.spv'}


def file_sha(path):
    digest = sha256()
    with path.open('rb') as source:
        for block in iter(lambda: source.read(1024 * 1024), b''):
            digest.update(block)
    return digest.hexdigest()


def extract_resources(package, stage):
    used = set()
    total = 0
    suffix = package.suffix.lower()
    with ExitStack() as stack:
        archives = [(stack.enter_context(ZipFile(package)), suffix, 0)]
        nested_count = 0
        for archive, kind, depth in archives:
            if kind == '.ipa' or depth == 2:
                continue
            names = set()
            for entry in archive.infolist():
                name = entry.filename
                if entry.is_dir() or name.startswith('__MACOSX/'):
                    continue
                nested = Path(name).suffix.lower()
                if kind == '.apk' and not re.fullmatch(r'(?:base|split_[\w.-]+)\.apk', name):
                    continue
                if nested not in {'.apk', '.ipa'}:
                    continue
                if nested_count >= 150 or name.casefold() in names or stat.S_ISLNK(entry.external_attr >> 16):
                    raise ValueError('Invalid nested archive inventory')
                names.add(name.casefold())
                nested_count += 1
                total += entry.file_size
                if entry.file_size > MAX_MEMBER or total > MAX_TOTAL:
                    raise ValueError('Nested archive exceeds import size limit')
                split = stage / f'nested-{nested_count}'
                with archive.open(entry) as src, split.open('xb') as dst:
                    shutil.copyfileobj(src, dst)
                archives.append((stack.enter_context(ZipFile(split)), nested, depth + 1))
        for archive, kind, _ in archives:
            for entry in archive.infolist():
                name = entry.filename
                if entry.is_dir() or name.startswith('__MACOSX/'):
                    continue
                if kind == '.ipa':
                    match = re.fullmatch(r'Payload/[^/]+\.app/Data/(.+)', name)
                elif kind == '.apk':
                    match = re.fullmatch(r'assets/Data/(.+)', name)
                else:
                    match = re.fullmatch(r'(?:(?:[^/]+/)*?Data/)?((?:Levels|Meshes|BlobPrefabs|Textures|Images|Resources|Volumes|Shaders)/.+)', name)
                if not match:
                    continue
                rel = match[1]
                parts = rel.split('/')
                if len(parts) < 2 or parts[0].lower() not in {
                    'levels', 'meshes', 'blobprefabs', 'textures', 'images', 'resources', 'volumes', 'shaders'
                } or (Path(parts[-1]).suffix.lower() not in RESOURCE_EXT and
                      not (parts[0] == 'Levels' and parts[-1] == 'Objects.level.bin.backup')):
                    continue
                if any(not SAFE_PART.fullmatch(p) or p.endswith(('.', ' ')) or
                       re.fullmatch(r'(?:CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])(?:\..*)?', p, re.I)
                       for p in parts) or stat.S_ISLNK(entry.external_attr >> 16):
                    raise ValueError(f'Invalid resource path {rel!r}')
                key = rel.casefold()
                if key in used:
                    raise ValueError(f'Duplicate resource {rel!r}')
                used.add(key)
                total += entry.file_size
                if len(used) > 40_000 or entry.file_size > MAX_MEMBER or total > MAX_TOTAL:
                    raise ValueError('Resources exceed import size limit')
                dest = stage.joinpath('assets', 'zlegacy', 'Data', *parts)
                dest.parent.mkdir(parents=True, exist_ok=True)
                with archive.open(entry) as src, dest.open('xb') as dst:
                    shutil.copyfileobj(src, dst)


def recover_objects(obj):
    # These exact damaged files are present in the supplied iOS 0.1.7 archive.
    backup = obj.with_suffix('.bin.backup')
    if not backup.is_file():
        return None
    try:
        if obj.stat().st_size == 88617 and backup.stat().st_size == 88617:
            data = obj.read_bytes()
            if sha256(data).hexdigest() == 'f6f8c2dd5a064aa71970d14aa5e7d973fa20b7d5fa56b5eb5762bc6908509335':
                if sha256(backup.read_bytes()).hexdigest() == 'a73bda65aebb0f8b3ecf18ec3cb7269861ab115a7500cc10cec92e33efff1522':
                    backup.replace(obj)
                    return 'Verified package backup'
        if obj.stat().st_size == 429:
            data = obj.read_bytes()
            if sha256(data).hexdigest() == '023d921612bd7b00813b4bc1f15705907be73c6d220459bc99f03bc5f06f5271':
                # Restore the field-name offset pointing to previewGridResolution.
                obj.write_bytes(data[:0x88] + (54).to_bytes(4, 'little') + data[0x8c:])
                return 'Repaired LevelParameters field-name offset'
        return None
    finally:
        backup.unlink(missing_ok=True)


def import_package(package, output, node="node"):
    if package.suffix.lower() not in {'.apk', '.ipa', '.zip'}:
        raise ValueError('请选择 APK、IPA 或 ZIP 文件')
    if output.exists():
        raise ValueError('Import destination already exists')
    package = package.resolve(strict=True)
    source_sha256 = file_sha(package)
    converter = Path(__file__).resolve().parent / 'legacy-converter' / 'meshes-035-to-03d.js'
    with TemporaryDirectory(prefix='.sky-import-', dir=output.parent) as folder:
        stage = Path(folder)
        extract_resources(package, stage)
        assets = stage / 'assets'
        levels = sorted((assets / 'zlegacy/Data/Levels').glob('*/Objects.level.bin'))
        imported, failed, recovered, converted = [], {}, {}, []
        for obj in levels:
            baked = obj.with_name('BstBaked.meshes')
            try:
                with obj.open('rb') as f:
                    if f.read(8) != b'TGCL\x01\x00\x00\x00':
                        raise ValueError('Unsupported Objects.level.bin header')
                with baked.open('rb') as f:
                    header = f.read(8)
                if len(header) != 8 or header[:4] != b'LVL0':
                    raise ValueError('Invalid BstBaked.meshes header')
                if int.from_bytes(header[4:], 'little') not in (0x3c, 0x3d):
                    dest = stage / 'converted.meshes'
                    dest.unlink(missing_ok=True)
                    result = subprocess.run([node, str(converter), str(baked), str(dest), '--verify'],
                                            capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=90,
                                            creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
                    if result.returncode or not dest.is_file():
                        raise ValueError((result.stderr or result.stdout).strip()[-700:] or 'Conversion failed')
                    dest.replace(baked)
                    converted.append(obj.parent.name)
                if recovery := recover_objects(obj):
                    recovered[obj.parent.name] = recovery
                imported.append(obj.parent.name)
            except (ValueError, FileNotFoundError, subprocess.TimeoutExpired) as exc:
                failed[obj.parent.name] = str(exc)
                shutil.rmtree(obj.parent)
        if not imported:
            raise ValueError('No compatible levels found. ' + json.dumps(failed, ensure_ascii=False))
        if file_sha(package) != source_sha256:
            raise ValueError('Source package changed during import')
        report = dict(package=package.name, source=str(package), source_sha256=source_sha256,
                      asset_root='zlegacy', levels=imported, skipped=failed, recovered=recovered,
                      converted=converted, native_levels=[name for name in imported if name not in converted and name not in recovered])
        (assets / 'import.json').write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding='utf-8')
        assets.rename(output)
        return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('package', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--node', default='node', help='Node.js executable for mesh conversion')
    args = parser.parse_args()
    try:
        print(json.dumps(import_package(args.package, args.output, args.node), ensure_ascii=True))
    except (OSError, ValueError, RuntimeError, BadZipFile) as exc:
        sys.stderr.buffer.write((str(exc) + '\n').encode('utf-8'))
        sys.exit(1)
