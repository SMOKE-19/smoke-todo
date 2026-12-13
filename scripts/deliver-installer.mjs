import { readFile } from 'node:fs/promises';
import { configPath, manifestPath, loadConfig, deliver } from './delivery.mjs';

const args = process.argv.slice(2);
if (args.length === 1 && ['--help','-h'].includes(args[0])) {
  console.log(`Usage: npm run desktop:deliver
Transfers the last successful Windows x64 installer to the configured user's Downloads.
Verifies SHA-256 and replaces only smoke-todo-latest-windows-x64-setup.exe.
Does not build, commit, or run the installer.

Local config: ${configPath}
{"enabled":true,"host":"desktop.example.org","user":"WINDOWS_USER","identityFile":"/absolute/path/to/ssh/key","port":22}
SSH host keys must already be trusted. Password prompts are disabled.
Build record: ${manifestPath}`);
} else if (args.length) {
  console.error('Unknown arguments. Use npm run desktop:deliver -- --help');
  process.exitCode = 2;
} else {
  try {
    const config = await loadConfig();
    if (!config) throw new Error('Desktop delivery is disabled. Configure .desktop-delivery.json first.');
    await deliver(JSON.parse(await readFile(manifestPath,'utf8')),config);
  } catch (error) {
    console.error(`Delivery failed: ${error.message}`);
    process.exitCode = 1;
  }
}
