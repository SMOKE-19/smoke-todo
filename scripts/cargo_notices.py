"""Build private Rust notice review drafts. No build, publication or license approval."""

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

from license_upstream import collect

REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index'
DOCUMENT = re.compile(r'licen[sc]e|unlicense|notice|copyright|copying|authors|patents|ofl\b|third[-_ ]party', re.I)
LICENSE = re.compile(r'licen[sc]e|unlicense|copying|ofl\b', re.I)
MAX_TEXT = 2 << 20


def sha(data):
    return hashlib.sha256(data).hexdigest()


def identity(package):
    return f"{package['name']}@{package['version']}"


def cargo(root, *args):
    return subprocess.check_output(['cargo', args[0], '--locked', '--offline', *args[1:]],
                                   cwd=root, stderr=subprocess.DEVNULL)


def targets(root, package, target):
    # Unlike metadata --filter-platform, tree can exclude dev/build/proc-macro edges.
    base = ['tree', '-p', package, '--target', target, '--prefix', 'none', '--format', '{p}']
    groups = {}
    for kind, edges in [('normal', 'normal,no-proc-macro'), ('build', 'normal,build')]:
        selection = set()
        for line in cargo(root, *base, '--edges', edges).decode().splitlines():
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


def packaged(archive, package, checksum, texts):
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
            for path in sorted(files):
                first = path.partition('/')[0]
                if path == declared or DOCUMENT.match(first):
                    remember(texts, row, f'crate:{name}/{path}', read(path),
                             path == declared or bool(LICENSE.match(first)))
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


def supplement(rows, texts, cache, online, pins):
    groups = defaultdict(list)
    for key, row in rows.items():
        if has_license(row):
            continue
        pin = pins.get(key)
        repo = lookup_repo(row)
        if pin and row['provenance'] != 'dirty-or-invalid' and (not row['revision'] or not repo):
            if (pin['checksum'] != row['checksum'] or not re.fullmatch('[a-f0-9]{40}', pin['revision'])
                    or (row['revision'] and (row['revision'], row['path_in_vcs']) !=
                        (pin['revision'], pin['path_in_vcs']))):
                raise ValueError('review pin mismatch')
            repo = repo or pin['repository']
            row.update(revision=pin['revision'], path_in_vcs=pin['path_in_vcs'],
                       provenance='manual-lead', basis=pin['basis'])
        if row['revision'] and repo:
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
    groups = targets(root, args.package, args.target)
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
        row = packaged(archive, p, locked[key], texts)
        row['scope'] = ('normal' if key in groups['normal'] else
                        'build' if key in groups['build'] else 'other')
        rows[key] = row
    if (not rows or rows.keys() != locked.keys() or not groups['normal'] <= groups['build']
            or groups['build'] - rows.keys() - set(local) or lock != (root / 'Cargo.lock').read_bytes()):
        raise ValueError('incomplete graph')
    pins = tomllib.loads(args.pins.read_text('utf-8')) if args.pins else {}
    output.mkdir(mode=0o700, parents=True, exist_ok=False)
    supplement(rows, texts, cache, args.online, pins)
    for row in rows.values():
        row['status'] = ('missing' if not has_license(row) else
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
                             for s in ('packaged-review', 'upstream-review', 'missing')}}))
    if any(r.get('lookup') == 'error' for r in rows.values()):
        return 2
    if args.expect_lock and args.expect_lock != sha(lock):
        print('Cargo.lock changed: review dependencies and notices before updating the baseline.', file=sys.stderr)
        return 1
    return int(args.require_text and any(not has_license(r) for r in rows.values()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=Path.cwd(), help='Cargo workspace root (default: cwd)')
    parser.add_argument('--package', required=True, help='Cargo package for default-feature normal edges')
    parser.add_argument('--target', default='x86_64-pc-windows-msvc', help='target triple (Windows x64 MSVC by default)')
    parser.add_argument('--output', type=Path, required=True, help='new private directory outside source')
    parser.add_argument('--cache', type=Path, help='private upstream cache outside source')
    parser.add_argument('--pins', type=Path, help='optional checksum-bound TOML leads for crates without VCS metadata')
    parser.add_argument('--online', action='store_true', help='allow pinned public GitHub lookups on cache misses')
    parser.add_argument('--expect-lock', help='fail on Cargo.lock SHA-256 drift (not an approval)')
    parser.add_argument('--require-text', action='store_true', help='fail if any package lacks a candidate license text')
    args = parser.parse_args()
    try:
        return audit(args)
    except (KeyError, ValueError, OSError, subprocess.SubprocessError, tarfile.TarError) as exc:
        print(f'Incomplete notice evidence: {type(exc).__name__}', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
