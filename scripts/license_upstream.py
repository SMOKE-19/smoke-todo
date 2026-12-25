"""Collect candidate texts, not a determination that they apply to the crate."""

import base64
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import re
import stat
import tempfile
import threading
import time
from urllib.parse import quote
import zipfile
import zlib


_REPO = re.compile(r'https://github\.com/([a-z0-9](?:[a-z0-9-]{0,37}[a-z0-9])?)/'
                   r'([a-z0-9_.-]{1,104})/?', re.ASCII | re.I)
_SHA = re.compile('[0-9a-f]{40}')
_NAME = re.compile(r'(?:licen[sc]es?|copying|notices?|copyrights?|authors|unlicense|patents|'
                   r'ofl|third[-_ .]?party(?:[-_ .]?(?:notices?|licen[sc]es?))?)(?:[-_. +].*)?',
                   re.I | re.ASCII)
_DOCUMENT_DIRS = {'license', 'licenses', 'licence', 'licences', 'copying', 'notices'}
_ARCHIVE = 8 << 20
_TEXT = 512 << 10
_INDEX = 2 << 20
_CACHE = 32 << 20
_ENTRIES = 256
_WRITE_LOCK = threading.Lock()
_RAW = 'raw.githubusercontent.com'


class _Oversize(OSError):
    pass


def _get(host, target, limit):
    # Fixed hosts only. No redirect handling, environment proxies, netrc or credentials.
    connection = http.client.HTTPSConnection(host, timeout=15)
    try:
        connection.request('GET', target, headers={'User-Agent': 'rust-notice-review'})
        with connection.getresponse() as response:
            if response.status == 404:
                return None
            if response.status != 200:
                raise OSError(f'{host}: HTTP {response.status}')
            length = response.length
            if length is not None and length > limit:
                raise _Oversize('GitHub response exceeds budget')
            data = response.read(limit + 1)
            if len(data) > limit:
                raise _Oversize('GitHub response exceeds budget')
            if length is not None and len(data) != length:
                raise OSError('incomplete GitHub response')
            return data
    except http.client.HTTPException as exc:
        raise OSError('GitHub transport failure') from exc
    finally:
        connection.close()


def _safe(name):
    return (isinstance(name, str) and name not in ('.', '..')
            and re.fullmatch(r'[\w.+ -]{1,255}', name) is not None)


def _candidate(name, in_documents):
    if not _safe(name) or not (in_documents or _NAME.fullmatch(name)):
        return False
    # Ignore things like license-check.py, LICENSE.svg, or licenses.json.
    ext = name.rpartition('.')[2]
    return ('.' not in name or not ext.isalpha() or ext.lower() in {
        'md', 'markdown', 'txt', 'text', 'rst', 'html', 'htm', 'rtf', 'license',
        'mit', 'apache', 'bsd', 'mpl', 'gpl', 'lgpl', 'isc', 'zlib', 'ofl',
        'lesser', 'lib', 'exception', 'exceptions'})


def _archive_index(data, revision):
    # Read only matching regular entries into memory. Never extract an archive to disk.
    files = {}
    total = 0
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            if not archive.filelist or (archive.comment and archive.comment != revision.encode()):
                raise OSError('unexpected GitHub archive revision')
            prefix = archive.filelist[0].filename.partition('/')[0]
            if not _safe(prefix) or not prefix.endswith('-' + revision):
                raise OSError('unexpected GitHub archive prefix')
            for item in archive.infolist():
                root, _, path = item.orig_filename.partition('/')
                if root != prefix:
                    raise OSError('inconsistent GitHub archive root')
                if item.is_dir() or stat.S_IFMT(item.external_attr >> 16) not in (0, stat.S_IFREG):
                    continue
                parent, _, name = path.rpartition('/')
                if not _candidate(name, parent.rpartition('/')[2].lower() in _DOCUMENT_DIRS):
                    continue
                if '/' in path and not all(map(_safe, parent.split('/'))):
                    continue
                total += item.file_size
                if item.file_size > _TEXT or total > _INDEX or len(files) >= 512:
                    raise _Oversize('archive candidate budget exceeded')
                if path in files or item.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
                    raise OSError('unexpected GitHub archive entry')
                files[path] = base64.b64encode(archive.read(item)).decode('ascii')
    except (zipfile.BadZipFile, zlib.error, RuntimeError, EOFError, ValueError) as exc:
        raise OSError('invalid GitHub archive') from exc
    return {'files': files}


def _tree(repo, sha):
    data = _get('api.github.com', f'/repos/{repo}/git/trees/{sha}', _INDEX)
    try:
        listing = json.loads(data) if data is not None else None
        if not isinstance(listing, dict) or listing.get('truncated') is not False:
            raise OSError('missing or incomplete GitHub tree')
        items = listing.get('tree')
        if not isinstance(items, list):
            raise OSError('invalid GitHub tree')
        for item in items:
            if (not isinstance(item, dict) or not isinstance(item.get('path'), str)
                    or item.get('mode') not in ('100644', '100755', '040000', '120000', '160000')
                    or not isinstance(item.get('sha'), str) or not _SHA.fullmatch(item['sha'])):
                raise OSError('invalid GitHub tree entry')
            if _safe(item['path']):
                yield item['path'], item['mode'], item['sha']
    except (ValueError, RecursionError) as exc:
        raise OSError('invalid GitHub tree response') from exc


def _extend(index, repo, revision, directories, online):
    # Large repositories: walk only the relevant trees, reusing ancestors across crates.
    # Never guess filenames or follow the URLs supplied by an API response.
    trees = index['trees']
    pending = [('', revision, False)]
    requests = 0
    changed = False
    while pending:
        parent, sha, documents = pending.pop()
        if parent not in trees:
            if not online:
                return None
            requests += 1
            if requests > 32:
                raise OSError('GitHub request budget exceeded')
            changed = True
            children = trees[parent] = {}
            for name, mode, child in _tree(repo, sha):
                if mode == '040000' and not documents:
                    children[name] = child
                elif mode in ('100644', '100755') and _candidate(name, documents):
                    requests += 1
                    if requests > 32:
                        raise OSError('GitHub request budget exceeded')
                    path = parent + name
                    data = _get(_RAW, f'/{repo}/{revision}/{quote(path)}', _TEXT)
                    if data is None:
                        raise OSError('GitHub tree file missing')
                    index['files'][path] = base64.b64encode(data).decode('ascii')
        for name, child in trees[parent].items():
            directory = parent + name + '/'
            if directory in directories or name.lower() in _DOCUMENT_DIRS:
                pending.append((directory, child, name.lower() in _DOCUMENT_DIRS))
    return changed


def _checksum(path, payload):
    digest = hashlib.sha256(path.name.encode())
    digest.update(payload)
    return digest.digest()


def _load(path):
    try:
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_size > 2 * _INDEX:
            raise OSError('invalid upstream cache entry')
        with path.open('rb') as stream:
            checksum = stream.read(32)
            payload = stream.read()
    except FileNotFoundError:
        return None
    # Detect accidental corruption or a cache entry moved under another revision.
    if _checksum(path, payload) != checksum:
        raise OSError('invalid upstream cache checksum')
    index = json.loads(payload)
    if index.get('missing') and time.time() - info.st_mtime > 3600:
        return None
    return index


def _save(path, index):
    payload = json.dumps(index, sort_keys=True, separators=(',', ':')).encode()
    checksum = _checksum(path, payload)
    if len(payload) + len(checksum) > 2 * _INDEX:
        raise _Oversize('GitHub index exceeds budget')
    with _WRITE_LOCK:
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
            tmp = Path(stream.name)
            try:
                stream.write(checksum)
                stream.write(payload)
                stream.close()
                tmp.replace(path)
            finally:
                tmp.unlink(missing_ok=True)
        entries = []
        for entry in path.parent.glob('*.idx'):
            if not re.fullmatch(r'[a-f0-9]{64}\.idx', entry.name):
                continue
            try:
                info = entry.lstat()
            except FileNotFoundError:
                continue  # Concurrent eviction by another project.
            entries.append((info.st_mtime_ns, entry, info.st_size))
        total = 0
        for count, (_, entry, size) in enumerate(sorted(entries, reverse=True), 1):
            total += size
            if count > _ENTRIES or total > _CACHE:
                entry.unlink(missing_ok=True)


def collect(repository: str, revision: str, path_in_vcs: str, cache: Path, *,
            online: bool) -> list[tuple[str, bytes]]:
    """Return pinned raw URLs and candidate bytes, nearest directory first."""
    match = _REPO.fullmatch(repository) if isinstance(repository, str) else None
    if not match or not isinstance(revision, str) or not _SHA.fullmatch(revision):
        return []
    owner, name = match.groups()
    name = name.removesuffix('.git')
    if not name.strip('.') or len(name) > 100 or not isinstance(path_in_vcs, str):
        return []
    parts = path_in_vcs.split('/') if path_in_vcs else []
    if len(parts) > 16 or len(path_in_vcs) > 1024 or not all(map(_safe, parts)):
        return []
    repo = owner + '/' + name
    directories = {''}
    prefix = ''
    for part in parts:
        prefix += part + '/'
        directories.add(prefix)

    folder = cache / 'github-v1'
    if online:
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    elif not folder.exists():
        return []
    info = folder.lstat()
    if not stat.S_ISDIR(info.st_mode) or (os.name == 'posix' and (
            info.st_mode & 0o077 or info.st_uid != os.getuid())):
        raise OSError('upstream cache is not private')
    key = hashlib.sha256(f'{repo.lower()}/{revision}'.encode()).hexdigest()
    path = folder / (key + '.idx')
    index = _load(path)

    changed = index is None
    if changed:
        if not online:
            return []
        try:
            data = _get('codeload.github.com', f'/{repo}/zip/{revision}', _ARCHIVE)
            index = ({'files': {}, 'missing': True} if data is None
                     else _archive_index(data, revision))
        except _Oversize:
            index = {'files': {}, 'trees': {}}
    if 'trees' in index:
        extended = _extend(index, repo, revision, directories, online)
        if extended is None:
            return []
        changed |= extended
    if changed:
        _save(path, index)

    selected = []
    for path, encoded in index['files'].items():
        parent, sep, _ = path.rpartition('/')
        if parent.rpartition('/')[2].lower() in _DOCUMENT_DIRS:
            parent, sep, _ = parent.rpartition('/')
        if parent + sep in directories:
            selected.append((-len(parent), path, encoded))
    return [(f'https://{_RAW}/{repo}/{revision}/{quote(path)}', base64.b64decode(encoded))
            for _, path, encoded in sorted(selected)]
