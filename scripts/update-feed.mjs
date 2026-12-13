import { copyFile, mkdir, readFile, rename, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { root, sha256, manifestPath } from './delivery.mjs';

// Only generated installers and feed files may contain a deployment-specific URL.
export async function renderUpdater() {
  const template = await readFile(path.join(root, 'scripts/Update-SmokeTodo.cmd'), 'utf8');
  let base;
  try {
    base = (await readFile(path.join(root, '.update-base-url'), 'utf8')).trim();
  } catch (error) {
    if (error.code === 'ENOENT') return template;
    throw error;
  }
  let url;
  try {
    url = new URL(base);
  } catch {
    throw Error('Invalid .update-base-url: expected an HTTPS directory.');
  }
  if (url.protocol !== 'https:' || !url.hostname || url.username || url.password ||
      /['?#\s\\]/.test(base)) {
    throw Error('Invalid .update-base-url: expected a trusted HTTPS directory without credentials, query or fragment.');
  }
  const marker = "$base = ''";
  if (!template.includes(marker)) throw Error('Missing update URL placeholder.');
  return template.replace(marker, () => `$base = '${url.href.replace(/\/+$/, '')}/'`);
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
    await writeFile(temporary, JSON.stringify({ product:'smoke-todo', platform:'windows-x64',
      version:manifest.version, ui:manifest.ui ?? 'tauri', sha256:digest, exeSha256:manifest.exeSha256 }) + '\n');
    await rename(temporary, path.join(directory, 'latest.json'));
  } finally {
    await rm(temporary, { force:true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await stageUpdate(JSON.parse(await readFile(manifestPath, 'utf8')));
}
