"""Prepare private Rust notice drafts and optional Windows binary notices. No build or license approval."""

import argparse
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import tomllib

from license_upstream import _candidate, collect

REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index'
DOCUMENT = re.compile(r'licen[sc]e|unlicense|notice|copyright|copying|authors|patents|ofl\b|third[-_ ]party', re.I)
LICENSE = re.compile(r'licen[sc]e|unlicense|copying|ofl\b', re.I)
MAX_TEXT = 2 << 20
BINARY_PACKAGES = ('smoke-todo-gpui', 'smoke-todo-core')
WINDOWS_TARGETS = ('x86_64-pc-windows-msvc', 'x86_64-pc-windows-gnu')
EMBEDDED_SHA256 = 'ed447a353e5f604aafeee0b3732bbe74f3654b4452bd1f125f7290d2f21aab4a'


def sha(data):
    return hashlib.sha256(data).hexdigest()


def identity(package):
    return f"{package['name']}@{package['version']}"


def cargo(root, *args):
    return subprocess.check_output(['cargo', args[0], '--locked', '--offline', *args[1:]],
                                   cwd=root, stderr=subprocess.DEVNULL)


def targets(root, package, target, *, binary=False):
    # Unlike metadata --filter-platform, tree can exclude dev/build/proc-macro edges.
    base = ['tree', '--target', target, '--prefix', 'none', '--format', '{p}']
    for name in BINARY_PACKAGES if binary else (package,):
        base.extend(['-p', name])
    groups = {}
    for kind, edges in [('normal', 'normal,no-proc-macro'), ('build', 'normal,build')]:
        selection = set()
        for line in cargo(root, *base, '--edges', edges).decode().splitlines():
            if binary and not line:  # cargo tree separates package roots with a blank line.
                continue
            match = re.match(r'^(\S+) v(\S+)', line)
            if not match:
                raise ValueError('unexpected tree entry')
            selection.add('@'.join(match.groups()))
        groups[kind] = selection
    return groups


def remember(texts, row, location, data, license_candidate):
    if not data.strip() or b'\0' in data or len(data) > MAX_TEXT:
        raise ValueError('invalid notice')
    try:
        data.decode('utf-8')
        utf8 = True
    except UnicodeDecodeError:
        utf8 = False
    key = sha(data)
    texts.setdefault(key, data)
    row['documents'].append({'source': location, 'sha256': key, 'utf8': utf8,
                             'license_candidate': license_candidate and utf8})


def _nested_notice(package, path):
    parent, _, filename = path.rpartition('/')
    first = parent.partition('/')[0]
    if not parent or first in {'tests', 'examples', 'docs', 'benches'} or first.endswith('-tests'):
        return False
    # These packages ship additional source trees not compiled by the default Windows build.
    if package == 'libsqlite3-sys' and first == 'sqlcipher':
        return False
    if package == 'tree-sitter' and path.startswith('src/wasm-stdlib/'):
        return False
    in_licenses = parent.rsplit('/', 1)[-1].lower().lstrip('.') in {
        'licenses', 'licences', 'license', 'licence', 'notices', 'copying'}
    return _candidate(filename, in_licenses)


def packaged(archive, package, checksum, texts, *, nested=None):
    name = f"{package['name']}-{package['version']}"
    row = {'checksum': checksum, 'documents': [], 'revision': None, 'path_in_vcs': '',
           'repository': None, 'license': None, 'provenance': 'unavailable'}
    with archive.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != checksum:
            raise ValueError('archive checksum mismatch')
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode='r:gz') as crate:
            files = {}
            for item in crate:
                prefix, _, path = item.name.partition('/')
                if prefix != name or not path or '..' in path.split('/') or path.startswith('/'):
                    raise ValueError('invalid crate path')
                if item.isdir():
                    continue
                if not item.isfile() or path in files:
                    raise ValueError('invalid crate member')
                files[path] = item

            def read(path):
                if files[path].size > MAX_TEXT:
                    raise ValueError('oversize document')
                return crate.extractfile(files[path]).read()

            manifest = read('Cargo.toml')
            if manifest != Path(package['manifest_path']).read_bytes():
                raise ValueError('unpacked manifest drift')
            info = tomllib.loads(manifest.decode())['package']
            if identity(info) != identity(package):
                raise ValueError('unexpected crate identity')
            row.update(license=info.get('license'), repository=info.get('repository'),
                       homepage=info.get('homepage'))
            if '.cargo_vcs_info.json' in files:
                vcs = json.loads(read('.cargo_vcs_info.json'))
                git = vcs['git']
                if not git.get('dirty') and re.fullmatch('[a-f0-9]{40}', git['sha1']):
                    row.update(revision=git['sha1'], path_in_vcs=vcs.get('path_in_vcs', ''),
                               provenance='crate-vcs')
                else:
                    row['provenance'] = 'dirty-or-invalid'
            declared = str(PurePosixPath(info['license-file'])) if info.get('license-file') else None
            if declared and declared not in files:
                raise ValueError('missing declared document')
            if nested is not None and 'MPL-2.0' in (row['license'] or ''):
                # A crates.io source offer is not sufficient for locally modified MPL files.
                folder = Path(package['manifest_path']).parent
                present = {f.relative_to(folder).as_posix() for f in folder.rglob('*') if f.is_file()}
                if present - {'.cargo-ok'} != files.keys() or any(
                        (folder / path).read_bytes() != read(path) for path in files):
                    raise ValueError(f'MPL source drift: {name}')
            for path in sorted(files):
                first = path.partition('/')[0]
                if path == declared or DOCUMENT.match(first):
                    remember(texts, row, f'crate:{name}/{path}', read(path),
                             path == declared or bool(LICENSE.match(first)))
                elif nested is not None and _nested_notice(package['name'], path):
                    # Additional attributions are not evidence of a license for the crate.
                    remember(texts, nested, f'crate:{name}/{path}', read(path), False)
    return row


def has_license(row):
    return any(doc['license_candidate'] for doc in row['documents'])


def lookup_repo(row):
    repo = row['repository']
    # Some monorepos use a GitHub tree link instead of a repository URL.
    # Accept only the packaged subdirectory; never request the named branch.
    link = repo or row.get('homepage') or ''
    tree = re.fullmatch(r'(https://github\.com/[^/]+/[^/]+)/tree/[^/]+/(.+)', link)
    if tree and tree[2] == row['path_in_vcs']:
        return tree[1]
    return repo.replace('http://github.com/', 'https://github.com/', 1) if repo else None


def _bundled(root, rows, texts, pins):
    if 'supplement' not in pins:
        return
    notice = (root / 'LICENSE-RUST-SUPPLEMENT.txt').read_bytes()
    apache = (root / 'LICENSE').read_bytes()
    if sha(notice) != pins['supplement']['sha256'] or sha(apache) != pins['supplement']['apache_sha256']:
        raise ValueError('bundled license checksum mismatch')
    headings = set(notice.decode('utf-8').splitlines())
    for key, pin in pins.items():
        selected = pin.get('selected')
        if not selected or key not in rows:
            continue
        row = rows[key]
        if pin['checksum'] != row['checksum'] or f'{key} | {selected}' not in headings:
            raise ValueError(f'bundled license pin mismatch: {key}')
        row['selected_license'] = selected
        remember(texts, row, 'workspace:LICENSE-RUST-SUPPLEMENT.txt', notice, selected != 'Apache-2.0')
        if selected == 'Apache-2.0':
            remember(texts, row, 'workspace:LICENSE', apache, True)


def supplement(rows, texts, cache, online, pins):
    groups = defaultdict(list)
    for key, row in rows.items():
        if 'selected_license' not in row and has_license(row):
            continue
        pin = pins.get(key, {})
        repo = lookup_repo(row)
        if 'revision' in pin and row['provenance'] != 'dirty-or-invalid' and (not row['revision'] or not repo):
            if (pin['checksum'] != row['checksum'] or not re.fullmatch('[a-f0-9]{40}', pin['revision'])
                    or (row['revision'] and (row['revision'], row['path_in_vcs']) !=
                        (pin['revision'], pin['path_in_vcs']))):
                raise ValueError('review pin mismatch')
            repo = repo or pin['repository']
            row.update(revision=pin['revision'], path_in_vcs=pin['path_in_vcs'],
                       provenance='manual-lead', basis=pin['basis'])
        if 'selected_license' not in row and row['revision'] and repo:
            row['lookup_repository'] = repo
            groups[repo, row['revision']].append(key)

    def fetch(group):
        (repo, rev), keys = group
        result = []
        for key in keys:
            try:
                docs = collect(repo, rev, rows[key]['path_in_vcs'], cache, online=online)
            except OSError:
                # Preserve evidence from other repositories, but never report success.
                rows[key]['lookup'] = 'error'
                break
            rows[key]['lookup'] = 'found' if docs else 'no-evidence'
            result.append((key, docs))
        for key in keys:
            rows[key].setdefault('lookup', 'error')
        return result

    with ThreadPoolExecutor(max_workers=4) as pool:
        for result in pool.map(fetch, groups.items()):
            for key, documents in result:
                for url, data in documents:
                    path = url.split('/', 6)[-1]
                    remember(texts, rows[key], url, data, any(LICENSE.match(p) for p in path.split('/')))


def draft(path, rows, texts):
    used = set()
    with path.open('xb') as out:
        out.write(b'REVIEW DRAFT ONLY - not approved for distribution. Rust dependencies only.\n')
        for key, row in sorted(rows.items()):
            out.write(f"\n{key} | {row['license'] or 'CHECK LICENSE FILE'} | {row['status']}\n".encode())
            for doc in row['documents']:
                digest = doc['sha256']
                out.write(f"  {digest}  {doc['source']}\n".encode())
                if doc['utf8']:
                    used.add(digest)
                else:
                    out.write(f'  Non-UTF-8: review original {digest}.raw separately.\n'.encode())
        for digest in sorted(used):
            out.write(f'\n----- SHA-256 {digest} -----\n'.encode())
            out.write(texts[digest])
            out.write(b'\n')


def _binary_notices(root, path, rows, nested, texts):
    embedded = (root / 'LICENSE-RUST-EMBEDDED.txt').read_bytes()
    if sha(embedded) != EMBEDDED_SHA256:
        raise ValueError('embedded notice checksum mismatch')
    for key, checksum in re.findall(r'^\[(\S+) ([a-f0-9]{64})\]$', embedded.decode(), re.M):
        if key not in rows or rows[key]['checksum'] != checksum:
            raise ValueError(f'embedded archive mismatch: {key}')

    # Only archive bytes and checksum-bound supplements are distributable inputs.
    # In particular, never promote candidates from private upstream review caches.
    numbers = {}
    staging = path.with_suffix('.tmp')
    with staging.open('xb') as out:
        out.write(b'SMOKE TODO - Rust third-party notices (Windows x64)\n'
                  b'Application and verifier: default-feature runtime dependencies.\n'
                  b'Crate licenses are listed as declared. Archive notices can also cover optional components.\n'
                  b'Identical texts are reproduced once and referenced by number.\n')
        for key, row in sorted(rows.items()):
            if row.get('lookup') or not has_license(row):
                raise ValueError(f'unverified license: {key}')
            license_name = row['license'] or 'see license file'
            out.write(f'\n{key} | {license_name}\n'.encode())
            if 'selected_license' in row:
                out.write(f"  License used: {row['selected_license']}\n".encode())
            if 'MPL-2.0' in license_name:
                name, version = key.split('@')
                out.write(b'  The corresponding unmodified source is available free of charge under MPL-2.0:\n')
                out.write(f'  https://static.crates.io/crates/{name}/{name}-{version}.crate\n'.encode())
                out.write(f"  Source SHA-256: {row['checksum']}\n".encode())
            for doc in row['documents'] + nested[key]['documents']:
                digest = doc['sha256']
                if digest not in numbers:
                    data = texts[digest]
                    if not doc['utf8'] or re.search(rb'[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]', data):
                        raise ValueError(f'invalid notice text: {key}')
                    numbers[digest] = len(numbers) + 1
                source = doc['source'].split(':', 1)[1]
                out.write(f'  [{numbers[digest]}] {source}\n'.encode())
        out.write(b'\n' + embedded)
        for digest, number in numbers.items():
            out.write(f'\n----- [{number}] -----\n'.encode())
            out.write(texts[digest])
            out.write(b'\n')
    staging.replace(path)


def audit(args):
    root = args.root.resolve()
    output = args.output.resolve()
    cache = args.cache.resolve() if args.cache else output / 'cache'
    if output.is_relative_to(root) or cache.is_relative_to(root):
        raise ValueError('use a private directory outside the source')
    lock = (root / 'Cargo.lock').read_bytes()
    data = tomllib.loads(lock.decode())['package']
    if any(p.get('source', REGISTRY) != REGISTRY for p in data):
        raise ValueError('unexpected registry')
    locked = {identity(p): p['checksum'] for p in data if 'source' in p}
    if len(set(map(identity, data))) != len(data):
        raise ValueError('ambiguous package')
    metadata = json.loads(cargo(root, 'metadata', '--format-version=1', '--all-features'))
    if Path(metadata['workspace_root']).resolve() != root:
        raise ValueError('unexpected workspace')
    if args.binary_notices and (args.package != BINARY_PACKAGES[0] or args.target not in WINDOWS_TARGETS
                                or not args.expect_lock or not args.pins or args.online):
        raise ValueError('binary notices require locked offline Windows inputs')
    groups = targets(root, args.package, args.target, binary=args.binary_notices)
    nested = {}
    rows, texts, local = {}, {}, []
    for p in metadata['packages']:
        key = identity(p)
        folder = Path(p['manifest_path']).parent
        if p['source'] is None:
            folder.resolve().relative_to(root)
            local.append(key)
            continue
        if p['source'] != REGISTRY or folder.parent.parent.name != 'src':
            raise ValueError('unsupported cargo source')
        archive = folder.parents[2] / 'cache' / folder.parent.name / (folder.name + '.crate')
        if args.binary_notices and key in groups['normal']:
            nested[key] = {'documents': []}
        row = packaged(archive, p, locked[key], texts, nested=nested.get(key))
        row['scope'] = ('normal' if key in groups['normal'] else
                        'build' if key in groups['build'] else 'other')
        rows[key] = row
    if (not rows or rows.keys() != locked.keys() or not groups['normal'] <= groups['build']
            or groups['build'] - rows.keys() - set(local) or lock != (root / 'Cargo.lock').read_bytes()):
        raise ValueError('incomplete graph')
    if args.binary_notices:
        roots = {key.split('@')[0] for key in local if key in groups['normal']}
        if not nested or not roots.issuperset(BINARY_PACKAGES):
            raise ValueError('incomplete binary graph')
    pins = tomllib.loads(args.pins.read_text('utf-8')) if args.pins else {}
    _bundled(root, rows, texts, pins)
    output.mkdir(mode=0o700, parents=True, exist_ok=False)
    supplement(rows, texts, cache, args.online, pins)
    for row in rows.values():
        row['status'] = ('missing' if not has_license(row) else
                         'bundled-review' if 'selected_license' in row else
                         'upstream-review' if row.get('lookup') else 'packaged-review')
    for digest in {doc['sha256'] for r in rows.values() for doc in r['documents'] if not doc['utf8']}:
        (output / f'{digest}.raw').write_bytes(texts[digest])
    target = {k: r for k, r in rows.items() if r['scope'] == 'normal'}
    report = {'lock_sha256': sha(lock), 'target': args.target, 'package': args.package,
              'local_review': sorted(local), 'dependencies': rows}
    (output / 'evidence.json').write_text(json.dumps(report, sort_keys=True, indent=2) + '\n', 'utf-8')
    for name, selected in [('all', rows), ('normal', target)]:
        draft(output / f'THIRD-PARTY-NOTICES.{name}.txt', selected, texts)
        print(json.dumps({'scope': name, 'registry': len(selected),
                          'no_packaged_document': sum(not any(d['source'].startswith('crate:') for d in r['documents']) for r in selected.values()),
                          **{s: sum(r['status'] == s for r in selected.values())
                             for s in ('packaged-review', 'upstream-review', 'bundled-review', 'missing')}}))
    if any(r.get('lookup') == 'error' for r in rows.values()):
        return 2
    if args.expect_lock and args.expect_lock != sha(lock):
        print('Cargo.lock changed: review dependencies and notices before updating the baseline.', file=sys.stderr)
        return 1
    required = rows if args.require_text else target if args.require_normal_text or args.binary_notices else {}
    if any(not has_license(r) for r in required.values()):
        return 1
    if args.binary_notices:
        _binary_notices(root, output / 'THIRD-PARTY-RUST.txt', target, nested, texts)
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=Path.cwd(), help='Cargo workspace root (default: cwd)')
    parser.add_argument('--package', required=True, help='Cargo package for default-feature normal edges')
    parser.add_argument('--target', default=WINDOWS_TARGETS[0], help='target triple (Windows x64 MSVC by default)')
    parser.add_argument('--output', type=Path, required=True, help='new private directory outside source')
    parser.add_argument('--cache', type=Path, help='private upstream cache outside source')
    parser.add_argument('--pins', type=Path, help='TOML checksums for bundled notices and upstream revision leads')
    parser.add_argument('--online', action='store_true', help='allow pinned public GitHub lookups on cache misses')
    parser.add_argument('--expect-lock', help='fail on Cargo.lock SHA-256 drift (not an approval)')
    parser.add_argument('--require-text', action='store_true', help='fail if any package lacks a candidate license text')
    parser.add_argument('--require-normal-text', action='store_true',
                        help='fail if any normal dependency for the selected target lacks a candidate license text')
    parser.add_argument('--binary-notices', action='store_true',
                        help='also write THIRD-PARTY-RUST.txt for the Windows x64 app and verifier; requires '
                             '--package smoke-todo-gpui, --pins and --expect-lock, without --online')
    args = parser.parse_args()
    try:
        return audit(args)
    except (KeyError, ValueError, OSError, subprocess.SubprocessError, tarfile.TarError) as exc:
        print(f'Incomplete notice evidence: {type(exc).__name__}', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
