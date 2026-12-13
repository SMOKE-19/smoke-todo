import { createHash, randomUUID } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import { spawn } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const configPath = path.join(root, '.desktop-delivery.json');
export const manifestPath = path.join(root, 'artifacts/last-windows-build.json');
export const installerName = 'smoke-todo-latest-windows-x64-setup.exe';

export function run(executable, args, options = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(executable, args, { cwd:root, ...options });
    let stdout = '', stderr = '';
    child.stdout?.on('data', chunk => { stdout += chunk; });
    child.stderr?.on('data', chunk => { stderr += chunk; });
    child.on('error', reject);
    child.on('close', code => code === 0 ? resolve(stdout.trim())
      : reject(new Error(`${executable} exited ${code}: ${stderr.trim() || stdout.trim()}`)));
  });
}

export async function sha256(file) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest('hex');
}

export async function loadConfig() {
  let config;
  try { config = JSON.parse(await readFile(configPath, 'utf8')); }
  catch (error) { if (error.code === 'ENOENT') return null; throw error; }
  if (!config.enabled) return null;
  if (!/^[a-zA-Z0-9][a-zA-Z0-9.-]*$/.test(config.host ?? '')
    || !/^[a-zA-Z0-9_.-]+$/.test(config.user ?? '')
    || typeof config.identityFile !== 'string' || !path.isAbsolute(config.identityFile)
    || !Number.isInteger(config.port ?? 22) || (config.port ?? 22) < 1 || (config.port ?? 22) > 65535) {
    throw new Error('Invalid .desktop-delivery.json: host, user, absolute identityFile, port (1–65535) required.');
  }
  return config;
}

const psquote = value => `'${String(value).replaceAll("'", "''")}'`;

export async function deliver(manifest, config) {
  const source = path.resolve(root, manifest.file);
  if (path.extname(source).toLowerCase() !== '.exe') throw new Error('Only Windows .exe installers can be delivered.');
  const digest = await sha256(source);
  if (digest !== manifest.sha256) throw new Error('Installer differs from the recorded build. Rebuild before delivery.');
  const target = `${config.user}@${config.host}`;
  const options = ['-i',config.identityFile,'-o','IdentitiesOnly=yes','-o','BatchMode=yes',
    '-o','ConnectTimeout=10','-o','StrictHostKeyChecking=yes','-o','ServerAliveInterval=15','-o','ServerAliveCountMax=2'];
  const ps = script => run('ssh', [...options, '-p', String(config.port ?? 22), target,
    'powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand ' +
    Buffer.from("$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); " + script, 'utf16le').toString('base64')]);
  const info = JSON.parse(await ps(
    "$key='HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\User Shell Folders';" +
    "$folder=(Get-ItemProperty $key).'{374DE290-123F-4565-9164-39C4925E467B}';" +
    "if(-not $folder){$folder=Join-Path $env:USERPROFILE 'Downloads'};" +
    "$folder=[Environment]::ExpandEnvironmentVariables($folder);" +
    "New-Item -ItemType Directory -Path $folder -Force | Out-Null;" +
    "[pscustomobject]@{user=$env:USERNAME;downloads=$folder} | ConvertTo-Json -Compress"
  ));
  if (info.user?.toLowerCase() !== config.user.toLowerCase() || !/^[a-z]:[\\/]/i.test(info.downloads ?? '')) {
    throw new Error('Unexpected remote Windows user or Downloads path.');
  }
  const downloads = info.downloads.replaceAll('\\','/').replace(/\/$/, '');
  const partial = `${downloads}/.smoke-todo-${randomUUID()}.part`;
  const destination = `${downloads}/${installerName}`;
  try {
    await run('scp', [...options, '-P',String(config.port ?? 22), source, `${target}:${partial}`]);
    await ps(
      `$part=${psquote(partial)}; $dest=${psquote(destination)};` +
      `if((Get-FileHash -Algorithm SHA256 -LiteralPath $part).Hash -ne ${psquote(digest)}){throw 'Installer SHA-256 mismatch'};` +
      "Move-Item -LiteralPath $part -Destination $dest -Force;" +
      `if((Get-FileHash -Algorithm SHA256 -LiteralPath $dest).Hash -ne ${psquote(digest)}){throw 'Latest installer SHA-256 mismatch'}`
    );
  } catch (error) {
    try { await ps(`Remove-Item -LiteralPath ${psquote(partial)} -Force -ErrorAction SilentlyContinue`); } catch { /* Retain the original transfer error. */ }
    throw error;
  }
  const result = { ...manifest, remoteName:installerName, deliveredAt:new Date().toISOString(), target, destination, latest:destination };
  await writeFile(path.join(root,'artifacts/last-delivery.json'), JSON.stringify(result,null,2) + '\n');
  console.log(`Verified delivery: ${target}:${destination}\nSHA-256: ${digest}`);
  return result;
}
