# -*- mode: python ; coding: utf-8 -*-
# Build with: python -m PyInstaller --noconfirm --clean FitGirlDownloader.spec
import os

datas = [('assets', 'assets')]

# Bundle 7-Zip so extraction works on machines without it. 7z.exe needs 7z.dll for RAR support.
seven_zip = None
for root in (os.environ.get('ProgramFiles'), os.environ.get('ProgramW6432'), os.environ.get('ProgramFiles(x86)')):
    if root and os.path.isfile(os.path.join(root, '7-Zip', '7z.exe')):
        seven_zip = os.path.join(root, '7-Zip')
        break
if seven_zip:
    for name in ('7z.exe', '7z.dll', 'License.txt'):
        if os.path.isfile(os.path.join(seven_zip, name)):
            datas.append((os.path.join(seven_zip, name), '7zip'))
else:
    print('WARNING: 7-Zip not found on this machine; the build will rely on 7-Zip being installed at runtime.')

a = Analysis(
    ['gui.py'],
    pathex=[],
    binaries=[],
    datas=datas,
    hiddenimports=[],
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=[],
    noarchive=False,
    optimize=0,
)
pyz = PYZ(a.pure)

exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name='FitGirlDownloader',
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=False,
    disable_windowed_traceback=False,
    argv_emulation=False,
    target_arch=None,
    codesign_identity=None,
    entitlements_file=None,
    icon=['assets/icon.ico'],
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=False,
    upx_exclude=[],
    name='FitGirlDownloader',
)
