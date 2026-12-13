import { copyFile, mkdir, readFile, rename, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { root, sha256, manifestPath } from './delivery.mjs';

// Always bundle the public updater, including on machines with legacy feed settings.
export async function renderUpdater() {
  return readFile(path.join(root, 'scripts/Update-SmokeTodo.cmd'), 'utf8');
}

export function publicManifest({version, ui, sha256, exeSha256}) {
  return JSON.stringify({product:'smoke-todo', platform:'windows-x64', version, ui, sha256, exeSha256}) + '\n';
}

// Serve only the feed directory, never the project or the entire artifacts directory.
export async function stageUpdate(manifest, updater = null) {
  const directory = path.join(root, 'artifacts', 'update-feed');
  const source = path.resolve(root, manifest.file);
  const digest = manifest.sha256;
  if (!/^[a-f0-9]{64}$/.test(digest) || !['gpui', 'tauri'].includes(manifest.ui ?? 'tauri')
      || path.dirname(source) !== path.join(root, 'artifacts') || !source.endsWith('-setup.exe')) {
    throw new Error('Invalid Windows installer manifest');
  }
  await mkdir(directory, { recursive: true });
  const temporary = path.join(directory, `.stage-${randomUUID()}`);
  try {
    await copyFile(source, temporary);
    if (await sha256(temporary) !== digest) throw new Error('Windows installer checksum mismatch');
    await rename(temporary, path.join(directory, `${digest}.exe`));
    await writeFile(temporary, updater ?? await renderUpdater());
    await rename(temporary, path.join(directory, 'Update-SmokeTodo.cmd'));
    await writeFile(temporary, publicManifest({...manifest, ui:manifest.ui ?? 'tauri'}));
    await rename(temporary, path.join(directory, 'latest.json'));
  } finally {
    await rm(temporary, { force:true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await stageUpdate(JSON.parse(await readFile(manifestPath, 'utf8')));
}
