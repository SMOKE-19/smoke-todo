import { createHash } from 'node:crypto';
import { createReadStream, existsSync } from 'node:fs';
import { mkdir, readFile, writeFile, rename, mkdtemp, readdir, rm } from 'node:fs/promises';
import { spawn } from 'node:child_process';
import { homedir, tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const manifestPath = path.join(root, 'artifacts/last-windows-build.json');
const args = new Set(process.argv.slice(2));
const cross = args.has('--windows') && process.platform === 'linux';
const windows = cross || process.platform === 'win32';
const env = {...process.env};
const scratch = path.resolve(root, env.SMOKE_BUILD_TOOLS ?? 'target/scratch');
const target = cross ? 'x86_64-pc-windows-gnu' : 'x86_64-pc-windows-msvc';
const portable = path.resolve(root, env.CARGO_TARGET_DIR ?? (cross ? 'target/windows-check' : 'target'));
env.CARGO_TARGET_DIR = portable;

function run(executable, args, options = {}) {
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

async function sha256(file) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest('hex');
}

// Check the linked payload, not asset names: aliases retain the original paths.
async function checkIcons(binary, graph) {
  const kit = graph.packages.find(p=>p.name==='gpui-kit-assets' && p.version==='0.13.0');
  if (!kit) throw Error('Review embedded icons for this GPUI Kit version');
  const dir = path.dirname(kit.manifest_path);
  const defaults = (await readFile(path.join(dir,'default-icons.txt'),'utf8')).trim().split(/\r?\n/);
  const deny = new Set(['close','dash','github','inspector','resize-corner','sort-ascending',
    'sort-descending','star-fill','window-close','window-maximize','window-minimize','window-restore']);
  const names = defaults.map(file=>path.basename(file,'.svg'));
  names.push('code-xml','move-diagonal-2','square-dashed-mouse-pointer','x');
  for (const name of names) {
    const svg = await readFile(path.join(dir,'assets/icons',name+'.svg'));
    if (binary.includes(svg) === deny.has(name)) throw Error('Unexpected embedded icon set: '+name);
  }
}

async function main() {
  if (args.has('--help')) {
    console.log('node scripts/build-native.mjs [--windows] [--candidate]\n--windows: cross-build Windows x64 on Linux. Set SMOKE_BUILD_TOOLS for the cross toolchain, GPUI_SHADERS_DIR for matching compiled D3D11 shaders or install vkd3d-compiler.\n--candidate: write the installer and latest.json to artifacts/candidates without replacing the last build record.\nPackaging requires cargo fetch --locked, Python 3.11+, NSIS, 7-Zip and Rust standard library copyright notices.');
    return;
  }
  for (const arg of args) if (!['--windows','--candidate'].includes(arg)) throw Error(`Unknown option: ${arg}`);
  if (cross) {
    env.PATH = ['cross/rust/bin','cross/mingw/usr/bin','nsis/usr/bin'].map(p=>path.join(scratch,p)).concat(env.PATH).join(path.delimiter);
    env.NSISDIR = path.join(scratch,'nsis/usr/share/nsis');
    env.CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = 'x86_64-w64-mingw32-gcc';
    env.CARGO_BUILD_JOBS ??= '3';
  }
  const graph = windows && JSON.parse(await run('cargo',['metadata','--locked','--format-version','1','--filter-platform',target],{env}));
  if (cross) {
    if (!env.GPUI_SHADERS_DIR) {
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
    // OUT_DIR can be outside the checkout when several worktrees share a target cache.
    const prefixes = [[homedir(),'/user'],[env.CARGO_HOME || path.join(homedir(),'.cargo'),'/cargo'],
      [root,'/src'],[portable,'/target']];
    if (graph.build_directory && graph.build_directory !== portable) prefixes.push([graph.build_directory,'/build']);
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
    if (name === 'smoke-todo-gpui.exe') await checkIcons(binary,graph);
    for (const dir of [homedir(),root,env.CARGO_HOME,portable,graph.build_directory].filter(Boolean)) {
      for (const prefix of [dir,dir.replaceAll('\\','/')]) {
        if (binary.includes(prefix) || binary.includes(Buffer.from(prefix,'utf16le'))) {
          throw Error(`Private build path detected in ${name}. Check compiler path mappings.`);
        }
      }
    }
  }
  const {version} = graph.packages.find(pkg=>pkg.name==='smoke-todo-gpui');
  const packageFile = path.join(root,'package.json');
  if (existsSync(packageFile) && JSON.parse(await readFile(packageFile,'utf8')).version !== version) {
    throw Error('Desktop and Cargo versions differ');
  }
  const file = `artifacts/${args.has('--candidate')?'candidates/':''}smoke-todo-${version}-gpui-windows-x64-setup.exe`;
  const output = path.join(root,file);
  await mkdir(path.dirname(output),{recursive:true});
  const staging = await mkdtemp(path.join(path.dirname(output),'.package-'));
  try {
    const setup = path.join(staging,path.basename(output));
    const bin = path.join(portable,target,'release');
    const opt = cross ? '-D' : '/D';
    const lock = (await readFile(path.join(root,'scripts/reviewed-lock.sha256'),'utf8')).trim();
    const rustdoc = path.join(await run('rustc',['--print','sysroot'],{env}),'share/doc/rust');
    const mingw = path.join(scratch,'cross/mingw/usr/share/licenses/mingw-w64-crt/COPYING.MinGW-w64-runtime.txt');
    const audit = await mkdtemp(path.join(tmpdir(),'smoke-todo-notices-'));
    try {
      const notices = path.join(audit,'review');
      await run(cross?'python3':'python',['-B','scripts/cargo_notices.py','--package','smoke-todo-gpui',
        '--pins','scripts/license-pins.toml','--target',target,'--expect-lock',lock,
        '--require-normal-text','--binary-notices','--output',notices],{env,stdio:'inherit'});
      await run('makensis',[opt+'BIN='+bin,opt+'VERSION='+version,opt+'SETUP='+setup,
        opt+'NOTICES='+notices,opt+'RUSTDOC='+rustdoc,...(cross?[opt+'MINGW_NOTICE='+mingw]:[]),
        path.join(root,'native/installer.nsi')],{env,stdio:'inherit'});
      const extracted = path.join(staging,'extracted');
      const bundled7z = path.join(scratch,'7zip/usr/lib/7zip/7z');
      await run(cross && existsSync(bundled7z)?bundled7z:'7z',['x','-y','-o'+extracted,setup],{env});
      const contents = new Map([
        ['smoke-todo.new.exe',path.join(bin,'smoke-todo-gpui.exe')],
        ['tools/smoke-todo-verifier.exe',path.join(bin,'smoke-todo-verifier.exe')],
        ['THIRD-PARTY-RUST.txt',path.join(notices,'THIRD-PARTY-RUST.txt')],
        ['COPYRIGHT-library.html',path.join(rustdoc,'COPYRIGHT-library.html')],
      ]);
      if (cross) contents.set(path.basename(mingw),mingw);
      for (const name of ['LICENSE','THIRD_PARTY_NOTICES.txt','LICENSE-RUST-SUPPLEMENT.txt','LICENSE-GPUI-ASSETS.txt']) {
        contents.set(name,path.join(root,name));
      }
      for (const name of ['LICENSE','NOTICE','LICENSE-APACHE-DEPENDENCIES','LICENSE-LUCIDE','THIRD-PARTY.md']) {
        contents.set('vendor/smoke-ui/'+name,path.join(root,'native/vendor/smoke-ui',name));
      }
      for (const schema of ['report','request','specification','verifier']) {
        const name = schema+'.schema.json';
        contents.set('verifier-protocol/'+name,path.join(root,'core/protocol',name));
      }
      for (const [member,source] of contents) {
        if (await sha256(path.join(extracted,member)) !== await sha256(source)) throw Error('Installer content mismatch: '+member);
      }
      for (const item of await readdir(extracted,{recursive:true,withFileTypes:true})) {
        if (item.isDirectory()) continue;
        const file = path.relative(extracted,path.join(item.parentPath,item.name)).replaceAll('\\','/');
        if (!contents.has(file) && file !== 'uninstall.exe') throw Error('Unexpected installer file: '+file);
      }
    } finally { await rm(audit,{recursive:true,force:true}); }
    await rename(setup,output);
    const digest = await sha256(output);
    console.log(`${file}\nSHA-256: ${digest}`);
    const exeSha256=await sha256(path.join(portable,target,'release','smoke-todo-gpui.exe'));
    if (args.has('--candidate')) {
      const metadata = {product:'smoke-todo',platform:'windows-x64',version,ui:'gpui',sha256:digest,exeSha256};
      await writeFile(path.join(path.dirname(output),'latest.json'),JSON.stringify(metadata)+'\n');
      return;
    }
    let revision='uncommitted', dirty=true;
    try {
      revision=await run('git',['rev-parse','--short=12','HEAD']);
      dirty=Boolean(await run('git',['status','--porcelain']));
    } catch { /* Source archive without Git metadata. */ }
    const manifest = {file,version,ui:'gpui',sha256:digest,exeSha256,revision,dirty,builtAt:new Date().toISOString()};
    const tmp = path.join(staging,'manifest.json');
    await writeFile(tmp,JSON.stringify(manifest,null,2)+'\n');
    await rename(tmp,manifestPath);
  } finally {
    await rm(staging,{recursive:true,force:true});
  }
}
main().catch(error=>{console.error(error.message);process.exitCode=1;});
