// ABOUTME: Run a checkout qualification with disk-backed scratch and supervised children.
// ABOUTME: Preserve the original Node command, arguments and signal exit status.
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const probe = fileURLToPath(new URL('./active_test_workspace.py', import.meta.url));
if (!process.env.EARPH_TEST_WORK_ROOT || spawnSync(probe).status !== 0) {
  const launcher = fileURLToPath(new URL('./test-workspace', import.meta.url));
  const command = ['--', process.execPath, ...process.execArgv, ...process.argv.slice(1)];
  if (process.execve) process.execve(launcher, [launcher, ...command], process.env);
  const child = spawn(launcher, command, { stdio: 'inherit' });
  for (const signal of ['SIGHUP', 'SIGINT', 'SIGTERM']) {
    process.on(signal, () => child.kill(signal));
  }
  const status = await new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('close', (code, signal) => resolve(code ?? { SIGHUP: 129, SIGINT: 130, SIGTERM: 143 }[signal] ?? 1));
  });
  process.exit(status);
}
