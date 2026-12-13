import path from 'node:path';
import { homedir } from 'node:os';
import { existsSync } from 'node:fs';
import { mkdir, readFile, writeFile, rename, mkdtemp, readdir, rm } from 'node:fs/promises';
import { root, manifestPath, installerName, sha256, run, deliver, loadConfig } from './delivery.mjs';
import { publicManifest, renderUpdater, stageUpdate } from './update-feed.mjs';

const args = new Set(process.argv.slice(2));
const cross = args.has('--windows') && process.platform === 'linux';
const windows = cross || process.platform === 'win32';
const env = {...process.env};
const scratch = path.join(root, 'target/scratch');
const target = cross ? 'x86_64-pc-windows-gnu' : 'x86_64-pc-windows-msvc';
const portable = path.resolve(root, env.CARGO_TARGET_DIR ?? (cross ? 'target/windows-check' : 'target'));
env.CARGO_TARGET_DIR = portable;

async function main() {
  if (args.has('--help')) {
    console.log('node scripts/build-native.mjs [--windows] [--candidate]\n--windows: cross-build Windows x64 on Linux. Set GPUI_SHADERS_DIR to matching compiled D3D11 shaders, or install vkd3d-compiler.\n--candidate: package without changing the update feed or sending the installer.');
    return;
  }
  for (const arg of args) if (!['--windows','--candidate'].includes(arg)) throw Error(`Unknown option: ${arg}`);
  if (cross) {
    env.PATH = ['cross/rust/bin','cross/mingw/usr/bin','nsis/usr/bin'].map(p=>path.join(scratch,p)).concat(env.PATH).join(path.delimiter);
    env.NSISDIR = path.join(scratch,'nsis/usr/share/nsis');
    env.CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = 'x86_64-w64-mingw32-gcc';
    env.CARGO_BUILD_JOBS ??= '3';
    if (!env.GPUI_SHADERS_DIR) {
      const graph = JSON.parse(await run('cargo',['metadata','--locked','--format-version','1','--filter-platform',target],{env}));
      const crate = graph.packages.find(p=>p.name==='gpui-pre-d3d11');
      if (!crate) throw Error('GPUI D3D11 source missing from Cargo metadata');
      const source = path.join(path.dirname(crate.manifest_path),'src/shaders.hlsl');
      env.GPUI_SHADERS_DIR = path.join(portable,'shaders',await sha256(source));
      await mkdir(env.GPUI_SHADERS_DIR,{recursive:true});
      for (const name of ['quad','opaque_quad','shadow','path_tile','underline','monochrome_sprite','subpixel_sprite','polychrome_sprite']) {
        for (const [entry,stage] of [['vertex','vs'],['fragment','ps']]) {
          const file = path.join(env.GPUI_SHADERS_DIR,`${name}_${stage}.cso`);
          if (!existsSync(file)) {
            const temp = await mkdtemp(path.join(env.GPUI_SHADERS_DIR,'.compile-'));
            try {
              const output=path.join(temp,'shader.cso');
              await run('vkd3d-compiler',['-x','hlsl','-b','dxbc-tpf','-e',`${name}_${entry}`,'-p',stage+'_4_1','-o',output,source],{env});
              await rename(output,file);
            } finally { await rm(temp,{recursive:true,force:true}); }
          }
        }
      }
    }
    for (const name of ['quad','opaque_quad','shadow','path_tile','underline','monochrome_sprite','subpixel_sprite','polychrome_sprite']) {
      for (const stage of ['vs','ps']) {
        const content=await readFile(path.join(env.GPUI_SHADERS_DIR,`${name}_${stage}.cso`));
        if (content.toString('ascii',0,4)!=='DXBC') throw Error('Missing or invalid D3D11 shader: '+name);
      }
    }
  }
  const cargoArgs = ['build','--locked','--release','-p','smoke-todo-gpui','-p','smoke-todo-core','--bins'];
  if (windows) {
    cargoArgs.push('--target',target);
    // Rust embeds source paths in panic locations even after stripping symbols.
    const flags = env.CARGO_ENCODED_RUSTFLAGS?.split('\x1f') ?? (env.RUSTFLAGS ?? '').split(' ').filter(Boolean);
    const prefixes = [[homedir(),'/user'],[env.CARGO_HOME || path.join(homedir(),'.cargo'),'/cargo'],[root,'/src']];
    for (const [dir,alias] of prefixes) {
      flags.push(`--remap-path-prefix=${dir}=${alias}`);
    }
    env.CARGO_ENCODED_RUSTFLAGS = flags.join('\x1f');
    if (cross) {
      // Native dependencies also embed __FILE__ in assertions.
      const key = 'CFLAGS_x86_64_pc_windows_gnu';
      const maps = prefixes.filter(([dir]) => !/\s/.test(dir)).map(([dir,alias]) => `-ffile-prefix-map=${dir}=${alias}`);
      env[key] = [env[key], ...maps].filter(Boolean).join(' ');
    }
  }
  await run('cargo',cargoArgs,{env,stdio:'inherit'});
  if (!windows) return;
  for (const name of ['smoke-todo-gpui.exe','smoke-todo-verifier.exe']) {
    const binary = await readFile(path.join(portable,target,'release',name));
    for (const dir of [homedir(),root,env.CARGO_HOME].filter(Boolean)) {
      for (const prefix of [dir,dir.replaceAll('\\','/')]) {
        if (binary.includes(prefix) || binary.includes(Buffer.from(prefix,'utf16le'))) {
          throw Error(`Private build path detected in ${name}. Check compiler path mappings.`);
        }
      }
    }
  }
  const version = JSON.parse(await readFile(path.join(root,'package.json'),'utf8')).version;
  const file = `artifacts/${args.has('--candidate')?'candidates/':''}smoke-todo-${version}-gpui-windows-x64-setup.exe`;
  const output = path.join(root,file);
  await mkdir(path.dirname(output),{recursive:true});
  const staging = await mkdtemp(path.join(path.dirname(output),'.package-'));
  try {
    const setup = path.join(staging,path.basename(output));
    const updater = await renderUpdater();
    const updaterFile = path.join(staging,'Update-SmokeTodo.cmd');
    await writeFile(updaterFile,updater);
    const opt = cross ? '-D' : '/D';
    await run('makensis',[opt+'BIN='+path.join(portable,target,'release'),opt+'VERSION='+version,opt+'SETUP='+setup,opt+'UPDATER='+updaterFile,path.join(root,'native/installer.nsi')],{env,stdio:'inherit'});
    if (!existsSync(setup)) throw Error('NSIS did not produce the installer');
    if (cross) {
      const extracted = path.join(staging,'extracted');
      const bundled7z = path.join(scratch,'7zip/usr/lib/7zip/7z');
      await run(existsSync(bundled7z)?bundled7z:'7z',['x','-y','-o'+extracted,setup],{env});
      const bin = path.join(portable,target,'release');
      const contents = [
        ['smoke-todo.new.exe',path.join(bin,'smoke-todo-gpui.exe')],
        ['tools/smoke-todo-verifier.exe',path.join(bin,'smoke-todo-verifier.exe')],
        ['Update-SmokeTodo.cmd',updaterFile],
        ['THIRD_PARTY_NOTICES.txt',path.join(root,'THIRD_PARTY_NOTICES.txt')],
      ];
      for (const name of await readdir(path.join(root,'core/protocol'))) {
        if (name.endsWith('.schema.json')) contents.push(['verifier-protocol/'+name,path.join(root,'core/protocol',name)]);
      }
      for (const [member,source] of contents) {
        if (await sha256(path.join(extracted,member)) !== await sha256(source)) throw Error('Installer content mismatch: '+member);
      }
    }
    await rename(setup,output);
    const digest = await sha256(output);
    console.log(`${file}\nSHA-256: ${digest}`);
    const exeSha256=await sha256(path.join(portable,target,'release','smoke-todo-gpui.exe'));
    if (args.has('--candidate')) {
      await rename(updaterFile,path.join(path.dirname(output),'Update-SmokeTodo.cmd'));
      await writeFile(path.join(path.dirname(output),'latest.json'),publicManifest({version,ui:'gpui',sha256:digest,exeSha256}));
      return;
    }
    let revision='uncommitted';
    try { revision=await run('git',['rev-parse','--short=12','HEAD']); } catch { /* First local build. */ }
    const manifest = {file,version,ui:'gpui',sha256:digest,exeSha256,revision,dirty:Boolean(await run('git',['status','--porcelain'])),builtAt:new Date().toISOString(),remoteName:installerName};
    await stageUpdate(manifest,updater);
    const tmp = path.join(staging,'manifest.json');
    await writeFile(tmp,JSON.stringify(manifest,null,2)+'\n');
    await rename(tmp,manifestPath);
    const config=await loadConfig();
    if (config) await deliver(manifest,config);
  } finally {
    await rm(staging,{recursive:true,force:true});
  }
}
main().catch(error=>{console.error(error.message);process.exitCode=1;});
