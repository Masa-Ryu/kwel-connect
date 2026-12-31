// Guard tests only; these never launch Chrome or attest a real pair run.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { failureMessage, removeTestRoot, withCleanup } from '../test-native-chrome.mjs';

const systemError = Object.assign(new Error("ENOTEMPTY: directory not empty, rmdir '/private/path'"), { code: 'ENOTEMPTY', syscall: 'rmdir', path: '/private/path' });

test('failures log only system codes, never messages, paths or commands', () => {
  assert.equal(failureMessage('cleanup', systemError), 'Native Chrome failed at cleanup: ENOTEMPTY rmdir; private browser responses were not logged.');
  for (const error of [
    new Error('private'), undefined,
    Object.assign(new Error('private'), { code: 1, syscall: 'spawn /private/path' }),
    Object.assign(new Error('private'), { code: 'https://private.invalid/' }),
  ]) assert.equal(failureMessage('search', error), 'Native Chrome failed at search: private browser responses were not logged.');
  assert.equal(failureMessage('search', new assert.AssertionError({ message: 'Static check.' })), 'Native Chrome failed at search: Static check.');
});

test('cleanup failures fail the run without hiding an earlier failure', async context => {
  const logged = context.mock.method(console, 'error', () => {});
  context.mock.method(console, 'log', () => {});
  const original = new Error('original');
  const fail = error => async () => { throw error; };
  await assert.rejects(withCleanup(async () => {}, fail(systemError)), error => error === systemError);
  assert.equal(logged.mock.callCount(), 0);
  await assert.rejects(withCleanup(fail(original), fail(systemError)), error => error === original);
  assert.deepEqual(logged.mock.calls.map(call => call.arguments), [[failureMessage('clean up test Chrome', systemError)]]);
  let cleaned = false;
  await assert.rejects(withCleanup(fail(original), async () => { cleaned = true; }), error => error === original);
  assert.ok(cleaned);
});

test('cleanup survives a process that briefly keeps writing to the test root', async () => {
  const root = mkdtempSync(path.join(tmpdir(), 'kwel-native-cleanup-')), profile = path.join(root, 'profile');
  mkdirSync(profile);
  for (let index = 0; index < 200; index++) writeFileSync(path.join(profile, `seed-${index}`), '');
  const writer = spawn(process.execPath, ['-e', `
    const fs = require('node:fs'), end = Date.now() + 400;
    process.stdout.write('ready');
    for (let index = 0; Date.now() < end; index++) try { fs.writeFileSync(process.argv[1] + '/late-' + index, ''); } catch {}
  `, profile], { stdio: ['ignore', 'pipe', 'inherit'] });
  const exited = once(writer, 'exit');
  try {
    await once(writer.stdout, 'data');
    await removeTestRoot(root);
    assert.ok(!existsSync(root));
  } finally { await exited; rmSync(root, { recursive: true, force: true }); }
});
