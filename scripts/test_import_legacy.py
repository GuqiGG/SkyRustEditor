"""Regression checks for local archive import. Run with python -m unittest discover -s scripts."""
import io
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile

from import_legacy import extract_resources


class ExtractResourcesTests(unittest.TestCase):
    def test_resource_layouts(self):
        for suffix, entry in [
            ('.apk', 'assets/Data/Levels/Dawn/Objects.level.bin'),
            ('.ipa', 'Payload/Sky.app/Data/Levels/Dawn/Objects.level.bin'),
        ]:
            for split in ([False, True] if suffix == '.apk' else [False]):
                with self.subTest(suffix=suffix, split=split), tempfile.TemporaryDirectory() as folder:
                    stage = Path(folder)
                    package = stage / f'fixture{suffix}'
                    with ZipFile(package, 'w') as archive:
                        if split:
                            nested = io.BytesIO()
                            with ZipFile(nested, 'w') as inner:
                                inner.writestr(entry, b'level fixture')
                            archive.writestr('split_initial.apk', nested.getvalue())
                        else:
                            archive.writestr(entry, b'level fixture')
                        archive.writestr('AndroidManifest.xml', b'excluded fixture')
                    extract_resources(package, stage)
                    assets = stage / 'assets'
                    files = [p for p in assets.rglob('*') if p.is_file()]
                    self.assertEqual(files, [assets / 'zlegacy/Data/Levels/Dawn/Objects.level.bin'])
                    self.assertEqual(files[0].read_bytes(), b'level fixture')

    def test_zip_import_layouts(self):
        entry = 'Levels/Dawn/Objects.level.bin'
        for name, path in [
            (None, entry), (None, 'Sky/Data/' + entry),
            ('payload/game.ipa', 'Payload/Sky.app/Data/' + entry),
            ('payload/game.apk', 'assets/Data/' + entry),
            ('split_initial.apk', 'assets/Data/' + entry),
        ]:
            with self.subTest(name=name, path=path), tempfile.TemporaryDirectory() as folder:
                stage = Path(folder)
                package = stage / 'fixture.zip'
                with ZipFile(package, 'w') as archive:
                    if name:
                        nested = io.BytesIO()
                        with ZipFile(nested, 'w') as inner:
                            inner.writestr(path, b'fixture')
                        archive.writestr(name, nested.getvalue())
                    else:
                        archive.writestr(path, b'fixture')
                    archive.writestr('__MACOSX/._game.apk', b'ignored')
                extract_resources(package, stage)
                self.assertEqual((stage / 'assets/zlegacy/Data' / entry).read_bytes(), b'fixture')

    def test_native_android_shaders_and_textures_keep_exact_bytes(self):
        entries = {'Shaders/Bin/Mesh-13f.android.ref': b'reflection',
                   'Shaders/Bin/Mesh-13f.android.vs.spv': b'spirv',
                   'Images/Bin/ETC2/Stone.ktx': b'etc2-payload'}
        with tempfile.TemporaryDirectory() as folder:
            stage = Path(folder)
            package = stage / 'fixture.apk'
            with ZipFile(package, 'w') as archive:
                for path, data in entries.items():
                    archive.writestr('assets/Data/' + path, data)
            extract_resources(package, stage)
            for path, data in entries.items():
                self.assertEqual((stage / 'assets/zlegacy/Data' / path).read_bytes(), data)
            self.assertFalse((stage / 'assets/zlegacy/Data/Images/Bin/BC').exists())

    def test_disallowed_windows_resource_paths(self):
        for path in ['Levels/../Oops/Objects.level.bin', 'Meshes/Bin/CON.mesh']:
            with self.subTest(path=path), tempfile.TemporaryDirectory() as folder:
                stage = Path(folder)
                package = stage / 'fixture.apk'
                with ZipFile(package, 'w') as archive:
                    archive.writestr(f'assets/Data/{path}', b'fixture')
                with self.assertRaisesRegex(ValueError, 'Invalid resource path'):
                    extract_resources(package, stage)
