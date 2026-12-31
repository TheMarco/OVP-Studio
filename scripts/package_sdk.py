"""Bundle only the V5 SDK, minimal workspace sources and compatibility data."""
from hashlib import sha256
from pathlib import Path
import shutil
import subprocess
import tempfile
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parents[1]
KIT = 'OVP-Developer-Kit-v5'
V4 = 'OVP-Developer-Kit-v4'
CRATES = ['crates/ovp-time', 'crates/ovp-format', 'crates/ovp-domain']
DEPS = {'serde', 'serde_json', 'sha2', 'hex', 'chrono', 'thiserror', 'clap',
        'tempfile', 'jsonschema', 'dirs'}


def copy_tree(output, name):
    shutil.copytree(ROOT/name, output/name, ignore=shutil.ignore_patterns(
        '__pycache__', '.DS_Store', 'target', 'segments', '.ovp-local', '*.sqlite*'))


def build(output):
    shutil.copyfile(ROOT/"LICENSE-APACHE", output/"LICENSE-APACHE")
    for crate in CRATES:
        copy_tree(output, crate + '/src')
        shutil.copyfile(ROOT/crate/'Cargo.toml', output/crate/'Cargo.toml')
    copy_tree(output, KIT)
    copy_tree(output, "OVP-Shader-SDK")
    (output/"scripts").mkdir(exist_ok=True)
    for name in ("setup_vision.py", "vision.lock", "vision-tracking.lock"):
        shutil.copyfile(ROOT/"scripts"/name, output/"scripts"/name)
    for name in ['docs', 'schemas', 'fixture']:
        copy_tree(output, V4 + '/' + name)
    for name in ['examples/grade.json', 'evidence/rehearsal.json']:
        dst = output/V4/name
        dst.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(ROOT/V4/name, dst)
    (output/'README.md').write_text(
        '# OVP V5 SDK\n\nStart with the [developer guide](OVP-Developer-Kit-v5/README.md) '
        'and [specification](OVP-Developer-Kit-v5/OVP-Architecture-v5.md). '
        'Build and run the examples from this folder. The V4 reference is included for compatibility.\n\n'
        '[Shader SDK](OVP-Shader-SDK/README.md) · '
        '[MCP editing guide](OVP-Developer-Kit-v5/MCP-GUIDE.md) · '
        '[Offline editor manual](OVP-Developer-Kit-v5/Studio-Help.html)\n\n'
        'The four Rust crates use [Apache-2.0](LICENSE-APACHE). '
        'The shader examples, schema and guide retain their '
        '[separate license](OVP-Shader-SDK/README.md#license).\n')
    manifest = (ROOT/'Cargo.toml').read_text()
    common = manifest[manifest.index('[workspace.package]'):manifest.index('[workspace.dependencies]')]
    # The standalone SDK builds the same host proc macros on macOS.
    build_override = manifest[manifest.index('[profile.release.build-override]'):].split('\n[', 1)[0]
    deps = '\n'.join(line for line in manifest.splitlines() if line.partition(' =')[0] in DEPS)
    members = ', '.join(f'"{s}"' for s in [KIT, *CRATES])
    (output/'Cargo.toml').write_text(
        f'[workspace]\nresolver = "2"\nmembers = [{members}]\n\n{common}[workspace.dependencies]\n{deps}\n\n{build_override}\n')
    shutil.copyfile(ROOT/'Cargo.lock', output/'Cargo.lock')
    subprocess.run(['cargo','metadata','--offline','--format-version','1'],
                   cwd=output, stdout=subprocess.DEVNULL, check=True)
    # Generate from the staged project. Never copy a developer's local segments
    # or publish the transient reader/writer lock in the downloadable sample.
    study = output / KIT / 'examples/motion/Afterglow.ovp'
    check = ['cargo', 'run', '--quiet', '--offline', '--locked', '--bin', 'ovp-check', '--']
    for action in (['index'], ['validate', '--package']):
        subprocess.run([*check, *action, study], cwd=ROOT, stdout=subprocess.DEVNULL, check=True)
    files = sorted(p for p in output.rglob('*') if p.is_file() and p.name != '.segments.lock')
    (output/'SHA256SUMS').write_text(''.join(
        f'{sha256(p.read_bytes()).hexdigest()}  {p.relative_to(output).as_posix()}\n' for p in files))
    # Identical content should stay clean in git when release checks run again.
    bundle = output / (KIT + '.zip')
    with ZipFile(bundle, 'w') as archive:
        for path in [*files, output/'SHA256SUMS']:
            member = ZipInfo('OVP-SDK-5/'+path.relative_to(output).as_posix())
            member.external_attr = (0o100755 if path.stat().st_mode & 0o111 else 0o100644) << 16
            archive.writestr(member, path.read_bytes(), compress_type=ZIP_DEFLATED)
    shutil.move(bundle, ROOT / bundle.name)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='ovp-sdk-') as temp:
        build(Path(temp))
