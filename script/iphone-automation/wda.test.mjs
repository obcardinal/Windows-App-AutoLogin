import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import { readFileSync } from 'node:fs';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import timers from 'node:timers/promises';
import * as support from './support.mjs';
import { configureTestRun, dedicatedRunnerExecutable, dedicatedRunnerPids, tunnelEndpoint, profileApplicationMatches } from './wda.mjs';

const udid = '00000000-0000000000000001';
const device = { udid, paired: true, connected: true, transport: 'localNetwork', tunnelAddress: 'fd00::1', osVersion: '27.2' };

test('only the remainder of the polling interval is spent asleep after a readiness probe', async t => {
  let now = 0;
  const sleeps = [];
  const starts = [];
  t.mock.method(performance, 'now', () => now);
  t.mock.module('node:timers/promises', { namedExports: { setTimeout: async ms => { sleeps.push(ms); now += ms; } } });
  const { waitForRunnerReady } = await import('./wda.mjs?readiness-cadence');
  const child = Object.assign(new EventEmitter(), { exitCode: null, signalCode: null });
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, 'http://[::1]:8100/status');
    assert.equal(options.redirect, 'error');
    starts.push(now);
    if (starts.length === 1) { now += 100; throw new Error('unavailable'); }
    if (starts.length === 2) { now += 800; return Response.json({ value: { ready: false } }); }
    return Response.json({ value: { ready: true } });
  });
  await waitForRunnerReady('http://[::1]:8100', child, new AbortController().signal);
  assert.deepEqual(starts, [0, 500, 1300]);
  assert.deepEqual(sleeps, [400]);
});

for (const duringFetch of [false, true]) {
  const scenario = duringFetch ? 'during a status request' : 'during the polling interval';
  test(`an XCTest server marker ${scenario} wakes one sequential status probe`, async t => {
    t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: 0 });
    t.mock.method(performance, 'now', () => Date.now());
    t.mock.module('node:timers/promises', { namedExports: { setTimeout: timers.setTimeout } });
    const { waitForRunnerReady } = await import(`./wda.mjs?marker-during-fetch=${duringFetch}`);
    const child = Object.assign(new EventEmitter(), {
      exitCode: null, signalCode: null, stdout: new PassThrough(), stderr: new PassThrough(),
    });
    const output = duringFetch ? child.stderr : child.stdout;
    const otherOutput = duringFetch ? child.stdout : child.stderr;
    const firstReply = Promise.withResolvers();
    const starts = [];
    t.mock.method(globalThis, 'fetch', async (url, options) => {
      assert.equal(url, 'http://[::1]:8100/status');
      assert.equal(options.redirect, 'error');
      starts.push(performance.now());
      if (duringFetch && starts.length === 1) await firstReply.promise;
      return Response.json({ value: { ready: starts.length === 3 } });
    });
    const controller = new AbortController();
    const ready = waitForRunnerReady('http://[::1]:8100', child, controller.signal);
    t.after(async () => {
      firstReply.resolve();
      controller.abort();
      await ready.catch(() => {});
      child.stdout.destroy();
      child.stderr.destroy();
    });

    await timers.setImmediate();
    output.write(Buffer.from('ServerURL'));
    otherOutput.write(Buffer.from('Here->'));
    await timers.setImmediate();
    assert.deepEqual(starts, [0]);
    output.write(Buffer.from('Here->'));
    await timers.setImmediate();
    if (duringFetch) {
      assert.deepEqual(starts, [0]);
      firstReply.resolve();
      await timers.setImmediate();
    }
    assert.deepEqual(starts, [0, 0]);
    otherOutput.write(Buffer.from('ServerURLHere->'));
    await timers.setImmediate();
    t.mock.timers.tick(499);
    await timers.setImmediate();
    assert.deepEqual(starts, [0, 0]);
    t.mock.timers.tick(1);
    await timers.setImmediate();
    assert.deepEqual(starts, [0, 0, 500]);
    await ready;
  });
}

test('a ready reply is rejected if the runner exited, the deadline expired, or the caller cancelled', async t => {
  const { waitForRunnerReady } = await import('./wda.mjs');
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  for (const cause of ['exit', 'deadline', 'abort']) {
    const child = Object.assign(new EventEmitter(), { exitCode: null, signalCode: null, stdout: new PassThrough() });
    const controller = new AbortController();
    const fetch = t.mock.method(globalThis, 'fetch', async () => {
      child.stdout.write(Buffer.from('ServerURLHere->'));
      if (cause === 'exit') child.exitCode = 1;
      if (cause === 'deadline') now += 45000;
      if (cause === 'abort') controller.abort();
      return Response.json({ value: { ready: true } });
    });
    await assert.rejects(waitForRunnerReady('http://[::1]:8100', child, controller.signal),
      cause === 'abort' ? { name: 'AbortError' } : { code: 'wda_connection_failed' });
    fetch.mock.restore();
  }
});

test('Wi-Fi WDA attachment uses only the exact paired physical-device tunnel', () => {
  assert.equal(tunnelEndpoint(device, udid), 'http://[fd00::1]:8100');
  for (const delta of [{ udid: 'other' }, { paired: false }, { connected: false }, { transport: 'usb' },
    { tunnelAddress: '192.168.1.4' }, { tunnelAddress: 'example.com' }, { osVersion: '' }]) {
    assert.throws(() => tunnelEndpoint({ ...device, ...delta }, udid), { code: 'wifi_device_required' });
  }
});

test('WDA test launch binds only the tunnel address and deletes diagnostic attachments', () => {
  const original = { WebDriverAgentRunner: { EnvironmentVariables: { KEEP: 'unchanged', USE_IP: '' } } };
  const value = configureTestRun(original, device.tunnelAddress);
  assert.equal(original.WebDriverAgentRunner.EnvironmentVariables.USE_IP, '');
  assert.deepEqual(value.WebDriverAgentRunner.EnvironmentVariables, {
    KEEP: 'unchanged', USE_IP: 'fd00::1', USE_PORT: '8100', MJPEG_SERVER_PORT: '0',
  });
  assert.equal(value.WebDriverAgentRunner.UserAttachmentLifetime, 'keepNever');
  assert.equal(value.WebDriverAgentRunner.SystemAttachmentLifetime, 'keepNever');
  assert.throws(() => configureTestRun(original, '0.0.0.0'), { code: 'wda_build_failed' });
});

for (const groupExitAt of [75, Infinity]) {
  const graceful = Number.isFinite(groupExitAt);
  test(graceful ? 'cleanup returns promptly when the owned group exits on TERM'
    : 'cleanup gives surviving descendants the full grace period after their leader exits', async t => {
    let now = 0;
    const signals = [];
    t.mock.method(performance, 'now', () => now);
    t.mock.module('node:timers/promises', { namedExports: { setTimeout: async ms => { now += ms; } } });
    t.mock.method(process, 'kill', (pid, signal) => {
      assert.equal(pid, -99999999);
      if (now >= groupExitAt) throw Object.assign(new Error('missing'), { code: 'ESRCH' });
      if (signal !== 0) signals.push([signal, now]);
    });
    const { stopOwnedProcessGroup } = await import(`./wda.mjs?cleanup=${groupExitAt}`);
    await stopOwnedProcessGroup({ pid: 99999999, exitCode: 1, signalCode: null });
    if (graceful) {
      assert.deepEqual(signals, [['SIGTERM', 0]]);
      assert.ok(now >= groupExitAt && now <= groupExitAt + 50);
    } else {
      assert.deepEqual(signals, [['SIGTERM', 0], ['SIGKILL', 1200]]);
    }
  });
}

test('phone cleanup selects only this app dedicated signed WDA executable', () => {
  const bundle = 'com.obcardinal.WindowsAppAutoLogin.WebDriverAgentRunner';
  const url = 'file:///private/var/containers/Bundle/Application/ABC-123/WebDriverAgentRunner-Runner.app/';
  const app = { bundleIdentifier: `${bundle}.xctrunner`, builtByDeveloper: true, url };
  const executable = dedicatedRunnerExecutable({ result: { apps: [app, { ...app, bundleIdentifier: 'other.wda.xctrunner' }] } }, bundle);
  assert.equal(executable, `${url}WebDriverAgentRunner-Runner`);
  const pids = dedicatedRunnerPids({ result: { runningProcesses: [
    { executable, processIdentifier: 123 },
    { executable: executable.replace('ABC-123', 'DEF-456'), processIdentifier: 456 },
    { executable, processIdentifier: '123' },
  ] } }, executable);
  assert.deepEqual(pids, [123]);
  assert.equal(dedicatedRunnerExecutable({ result: { apps: [{ ...app, bundleIdentifier: 'other.wda.xctrunner' }] } }, bundle), null);
  assert.throws(() => dedicatedRunnerExecutable({ result: { apps: [app, app] } }, bundle), { code: 'wda_cleanup_unverified' });
  assert.throws(() => dedicatedRunnerExecutable({ result: { apps: [{ ...app, url: 'file:///another/app/' }] } }, bundle), { code: 'wda_cleanup_unverified' });
  assert.throws(() => dedicatedRunnerPids({}, executable), { code: 'wda_cleanup_unverified' });
});

const manifestName = 'WebDriverAgentRunner_iphoneos-arm64.xctestrun';

async function writeProducts(products) {
  const app = path.join(products, 'Debug-iphoneos', 'WebDriverAgentRunner-Runner.app');
  const plugin = path.join(app, 'PlugIns', 'WebDriverAgentRunner.xctest');
  await fs.mkdir(plugin, { recursive: true });
  await fs.writeFile(path.join(app, 'WebDriverAgentRunner-Runner'), 'fixture', { mode: 0o700 });
  await fs.writeFile(path.join(plugin, 'WebDriverAgentRunner'), 'fixture', { mode: 0o700 });
  await fs.writeFile(path.join(products, manifestName), 'fixture');
}

async function buildFixture(t) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'waal-wda-test-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const config = { runtime_dir: path.join(root, 'runtime'), development_team: 'TESTTEAM01', wda_bundle_id: support.teamRunnerBundle('TESTTEAM01'), device_udid: udid };
  const upstream = path.join(config.runtime_dir, 'node_modules/appium-xcuitest-driver/node_modules/appium-webdriveragent');
  await fs.mkdir(path.join(upstream, 'WebDriverAgent.xcodeproj'), { recursive: true });
  await fs.writeFile(path.join(upstream, 'package.json'), '{"version":"1.2.3"}');
  await fs.writeFile(path.join(upstream, 'WebDriverAgent.xcodeproj/project.pbxproj'), 'com.facebook.WebDriverAgentRunner');
  const fixture = {
    builds: [], readManifests: [], cdhash: 'a'.repeat(40),
    profileDevices: [udid], profileExpiry: '2099-01-01T00:00:00Z',
    build: async (_args, products) => { await writeProducts(products); return 0; },
  };
  t.mock.module('node:child_process', { namedExports: { spawn(file, args, options) {
    assert.equal(file, '/usr/bin/xcodebuild');
    assert.equal(options.detached, !args.includes('generic/platform=iOS'));
    const child = new EventEmitter();
    Object.assign(child, { pid: 99999998, exitCode: null, signalCode: null,
      kill: signal => { fixture.onChildSignal?.(signal); return true; } });
    if (args[0] === 'test-without-building') {
      fixture.launch(args, child);
      return child;
    }
    assert.equal(args.at(-1), 'build-for-testing');
    fixture.builds.push(args);
    const products = path.join(args[args.indexOf('-derivedDataPath') + 1], 'Build/Products');
    Promise.resolve().then(() => fixture.build(args, products)).then(
      code => { child.exitCode = code; child.emit('exit', code, null); }, cause => child.emit('error', cause));
    return child;
  } } });
  t.mock.method(process, 'kill', (pid, signal) => {
    if (fixture.running && pid === -fixture.running.pid) {
      if (signal === 'SIGTERM') fixture.running = null;
      return true;
    }
    throw Object.assign(new Error(), { code: 'ESRCH' });
  });
  const runQuiet = async (file, args) => {
    if (file === '/usr/bin/xcrun') return fixture.deviceCommand(args);
    if (file === '/usr/bin/security') { assert.deepEqual(args.slice(0, 3), ['cms', '-D', '-i']); return ''; }
    if (file === '/usr/bin/codesign') {
      const signature = `Identifier=${config.wda_bundle_id}.xctrunner\nTeamIdentifier=${config.development_team}\n`;
      return fixture.cdhash ? `${signature}CDHash=${fixture.cdhash}\n` : signature;
    }
    assert.equal(file, '/usr/bin/plutil');
    if (args[0] === '-extract') {
      if (args[1] === 'ProvisionedDevices') return JSON.stringify(fixture.profileDevices);
      if (args[1] === 'TeamIdentifier') return JSON.stringify([fixture.profileTeam ?? config.development_team]);
      if (args[1] === 'ApplicationIdentifierPrefix') return JSON.stringify([config.development_team]);
      if (args[1] === 'Entitlements.application-identifier') return fixture.profileBundle ?? `${config.development_team}.${config.wda_bundle_id}.xctrunner`;
      return fixture.profileExpiry;
    }
    if (args[1] === 'xml1') return '';
    fixture.readManifests.push(args.at(-1));
    if (fixture.manifest) return JSON.stringify(fixture.manifest);
    throw new Error('fixture plist');
  };
  t.mock.module('./support.mjs', { namedExports: {
    ...support, paths: () => ({ root }), deviceLockState: id => fixture.lockState(id), runQuiet,
  } });
  const api = await import(`./wda.mjs?fixture=${path.basename(root)}`);
  const signing = createHash('sha256').update(`${config.development_team}\n${config.wda_bundle_id}`).digest('hex').slice(0, 16);
  const host = path.join(root, `wda-host-products-1.2.3-${signing}`);
  const existing = path.join(root, `wda-derived-data-1.2.3-${signing}/Build/Products`);
  return Object.assign(fixture, { ...api, config, host, existing, root });
}

// Model XCTest and CoreDevice in the temporary product tree. No child process,
// phone, HTTP endpoint or real helper directory is used by these launches.
async function launchFixture(t, { existing = true } = {}) {
  const f = await buildFixture(t);
  if (existing) await writeProducts(f.existing);
  const bundleIdentifier = `${f.config.wda_bundle_id}.xctrunner`;
  f.manifest = { WebDriverAgentRunner: {
    BlueprintName: 'WebDriverAgentRunner', IsUITestBundle: true, IsXCTRunnerHostedTestBundle: true,
    UseUITargetAppProvidedByTests: true, TestHostBundleIdentifier: bundleIdentifier,
    TestHostPath: '__TESTROOT__/Debug-iphoneos/WebDriverAgentRunner-Runner.app',
    TestBundlePath: '__TESTHOST__/PlugIns/WebDriverAgentRunner.xctest',
    DependentProductPaths: ['__TESTROOT__/Debug-iphoneos/WebDriverAgentRunner-Runner.app'],
    EnvironmentVariables: {}, TestingEnvironmentVariables: { KEEP: 'unchanged' },
  } };
  f.app = { bundleIdentifier, builtByDeveloper: true, version: '1.0', bundleVersion: '1',
    url: 'file:///private/var/containers/Bundle/Application/ABC-123/WebDriverAgentRunner-Runner.app/' };
  f.events = [];
  f.launches = [];
  f.launch = (args, child) => {
    const file = args[args.indexOf('-xctestrun') + 1];
    const runner = JSON.parse(readFileSync(file, 'utf8')).WebDriverAgentRunner;
    const reuse = runner.UseDestinationArtifacts === true;
    assert.equal(args.includes('-allowProvisioningUpdates'), !reuse);
    f.events.push(reuse ? 'reuse' : 'install');
    f.launches.push({ reuse, runner, results: args[args.indexOf('-resultBundlePath') + 1] });
    f.running = child;
    f.onLaunch?.(child, reuse);
  };
  f.deviceCommand = args => {
    assert.deepEqual(args.slice(0, 3), ['devicectl', 'device', 'info']);
    assert.equal(args[args.indexOf('--device') + 1], f.config.device_udid);
    if (args[3] === 'apps') {
      assert.equal(args[args.indexOf('--bundle-id') + 1], bundleIdentifier);
      if (f.queryFails) throw new Error('device unavailable');
      return JSON.stringify({ result: { apps: f.app ? [f.app] : [] } });
    }
    assert.equal(args[3], 'processes');
    return JSON.stringify({ result: { runningProcesses: [] } });
  };
  f.lockState = id => {
    assert.equal(id, f.config.device_udid);
    f.events.push('lock');
    return f.locked;
  };
  f.locked = false;
  t.mock.method(globalThis, 'fetch', async () => {
    if (f.running) return Response.json({ value: { ready: true } });
    f.events.push('check listener');
    return new Response(null, { status: f.stillListening ? 200 : 503 });
  });
  f.device = { ...device };
  f.start = (signal = new AbortController().signal) =>
    f.startNativeWda(f.config, { ...f.device, udid: f.config.device_udid }, { signal });
  f.run = async () => (await f.start()).close();
  return f;
}

test('a successful install and shutdown enable destination-only XCTest on the same phone', async t => {
  const f = await launchFixture(t);
  const receipt = path.join(f.root, 'wda-installation.json');
  const session = await f.start();
  await assert.rejects(fs.stat(receipt), { code: 'ENOENT' });
  await session.close();
  assert.equal((await fs.stat(receipt)).mode & 0o777, 0o600);
  assert.match(JSON.parse(await fs.readFile(receipt, 'utf8')), /^[0-9a-f]{64}$/);
  f.device.tunnelAddress = 'fd00::2';
  await f.run();
  await f.run();
  assert.deepEqual(f.launches.map(l => l.reuse), [false, true, true]);
  const first = f.launches[0].runner;
  const reused = f.launches[1].runner;
  assert.equal(first.TestHostPath, f.manifest.WebDriverAgentRunner.TestHostPath);
  assert.equal(reused.TestHostBundleIdentifier, f.app.bundleIdentifier);
  assert.equal(reused.UITargetAppBundleIdentifier, reused.TestHostBundleIdentifier);
  assert.equal(reused.TestBundleDestinationRelativePath, first.TestBundlePath);
  assert.equal(reused.UseUITargetAppProvidedByTests, true);
  for (const key of ['TestHostPath', 'TestBundlePath', 'UITargetAppPath', 'DependentProductPaths']) assert.ok(!(key in reused));
  assert.deepEqual(reused.TestingEnvironmentVariables, { KEEP: 'unchanged' });
  assert.deepEqual(reused.EnvironmentVariables, { USE_IP: f.device.tunnelAddress, USE_PORT: '8100', MJPEG_SERVER_PORT: '0' });
  assert.equal(reused.SystemAttachmentLifetime, 'keepNever');
  assert.equal(reused.UserAttachmentLifetime, 'keepNever');
  assert.deepEqual(f.builds, []);
});

test('a newly built runner only needs a single build and install', async t => {
  const f = await launchFixture(t, { existing: false });
  await f.run();
  await f.run();
  assert.equal(f.builds.length, 1);
  assert.deepEqual(f.launches.map(l => l.reuse), [false, true]);
});

for (const [reason, change] of [
  ['removed app', f => { f.app = null; }],
  ['replaced app at the same version', f => { f.app.url = f.app.url.replace('ABC-123', 'DEF-456'); }],
  ['unavailable app metadata', f => { f.queryFails = true; }],
  ['different signed product', f => { f.cdhash = 'b'.repeat(40); }],
  ['missing CDHash', f => { f.cdhash = null; }],
  ['damaged receipt', f => fs.writeFile(path.join(f.root, 'wda-installation.json'), '{')],
  ['non-private receipt', f => fs.chmod(path.join(f.root, 'wda-installation.json'), 0o644)],
  ['expired profile', f => { f.profileExpiry = '2000-01-01T00:00:00Z'; }],
  ['incompatible XCTest manifest', f => { f.manifest.WebDriverAgentRunner.UseUITargetAppProvidedByTests = false; }],
  ['different provisioned phone', f => {
    f.config.device_udid = '00000000-0000000000000002';
    f.profileDevices.push(f.config.device_udid);
  }],
]) {
  test(`XCTest installs normally after a cache miss due to ${reason}`, async t => {
    const f = await launchFixture(t);
    await f.run();
    await change(f);
    const session = await f.start();
    f.queryFails = false;
    await session.close();
    assert.deepEqual(f.launches.map(l => l.reuse), [false, false]);
  });
}

for (const failure of ['wda_connection_failed', 'wda_cleanup_unverified']) {
  test(`the first install cannot qualify for reuse after ${failure}`, async t => {
    const f = await launchFixture(t);
    if (failure === 'wda_connection_failed') f.onLaunch = child => { child.exitCode = 65; };
    else f.stillListening = true;
    await assert.rejects(f.run(), { code: failure });
    f.onLaunch = undefined;
    f.stillListening = false;
    await f.run();
    assert.deepEqual(f.launches.map(l => l.reuse), [false, false]);
  });
}

test('an early destination launch failure cleans up before one normal XCTest install', async t => {
  const f = await launchFixture(t);
  await f.run();
  f.events.length = 0;
  f.onLaunch = (child, reuse) => { if (reuse) child.exitCode = 65; };
  await f.run();
  assert.deepEqual(f.events, ['reuse', 'check listener', 'lock', 'install', 'check listener']);
  assert.notEqual(f.launches[1].results, f.launches[2].results);
  assert.deepEqual(f.launches[2].runner, f.launches[0].runner);
  assert.ok(!(await fs.readdir(f.root)).some(name => name.startsWith('session-results-')));
});

test('a failed fallback install ends the request without additional retries', async t => {
  const f = await launchFixture(t);
  await f.run();
  f.onLaunch = child => { child.exitCode = 65; };
  await assert.rejects(f.start(), { code: 'wda_connection_failed' });
  assert.deepEqual(f.launches.map(l => l.reuse), [false, true, false]);
});

test('a destination timeout defers the normal install until the next request', async t => {
  const f = await launchFixture(t);
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  await f.run();
  f.onLaunch = () => { now += 45000; };
  await assert.rejects(f.start(), { code: 'wda_connection_failed' });
  assert.deepEqual(f.launches.map(l => l.reuse), [false, true]);
  f.onLaunch = undefined;
  await f.run();
  assert.deepEqual(f.launches.map(l => l.reuse), [false, true, false]);
});

test('a fallback install shares the original launch deadline', async t => {
  const f = await launchFixture(t);
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  await f.run();
  f.onLaunch = (child, reuse) => {
    if (reuse) child.exitCode = 65;
    now += 23000;
  };
  await assert.rejects(f.start(), { code: 'wda_connection_failed' });
  assert.deepEqual(f.launches.map(l => l.reuse), [false, true, false]);
});

for (const [reason, expected] of [
  ['abort', { name: 'AbortError' }],
  ['failed cleanup', { code: 'wda_cleanup_unverified' }],
  ['locked phone', { code: 'wda_connection_failed' }],
  ['unknown lock state', { code: 'wda_connection_failed' }],
]) {
  test(`destination launch cannot retry after ${reason}`, async t => {
    const f = await launchFixture(t);
    await f.run();
    const controller = new AbortController();
    f.onLaunch = child => {
      child.exitCode = 65;
      if (reason === 'abort') controller.abort();
      if (reason === 'failed cleanup') f.stillListening = true;
      if (reason === 'locked phone') f.locked = true;
      if (reason === 'unknown lock state') f.locked = null;
    };
    await assert.rejects(f.start(controller.signal), expected);
    assert.deepEqual(f.launches.map(l => l.reuse), [false, true]);
  });
}

test('host preparation reuses existing signed products and requires no selected phone', async t => {
  const f = await buildFixture(t);
  await writeProducts(f.existing);
  const hostConfig = { ...f.config, get device_udid() { throw new Error('host preparation used phone selection'); } };
  await f.prepareHostRunner(hostConfig, new AbortController().signal);
  assert.deepEqual(f.builds, []);
  assert.deepEqual(f.readManifests, []);
});

test('Apple development wildcard profiles match only their own bundle prefix', () => {
  const application = 'PERSONAL01.com.obcardinal.WindowsAppAutoLogin.PERSONAL01.WebDriverAgentRunner.xctrunner';
  assert.equal(profileApplicationMatches(application, application), true);
  assert.equal(profileApplicationMatches('PERSONAL01.*', application), true);
  assert.equal(profileApplicationMatches('PERSONAL01.com.obcardinal.*', application), true);
  for (const pattern of ['OTHERTEAM1.*', 'PERSONAL01.com.other.*', '*', 'PERSONAL01.*.xctrunner', 'PERSONAL01..*']) {
    assert.equal(profileApplicationMatches(pattern, application), false);
  }
});

test('host build uses local signing and publishes complete products for foreground reuse', async t => {
  const f = await buildFixture(t);
  const signal = new AbortController().signal;
  const hostConfig = { ...f.config, get device_udid() { throw new Error('host preparation used phone selection'); } };
  await f.prepareHostRunner(hostConfig, signal);
  await f.prepareHostRunner(hostConfig, signal);
  const [args] = f.builds;
  assert.equal(args[args.indexOf('-destination') + 1], 'generic/platform=iOS');
  assert.ok(args.includes('DEVELOPMENT_TEAM=TESTTEAM01'));
  assert.ok(args.includes('CODE_SIGN_IDENTITY=Apple Development'));
  assert.ok(!args.includes('-allowProvisioningUpdates'));
  assert.ok(!args.includes('-allowProvisioningDeviceRegistration'));
  assert.ok(!args.some(arg => arg.includes(udid)));
  await assert.rejects(f.startNativeWda(f.config, device, { signal }), /fixture plist/);
  assert.equal(f.builds.length, 1);
  assert.deepEqual(f.readManifests, [path.join(f.host, manifestName)]);
  assert.ok(!(await fs.readdir(f.root)).some(item => item.startsWith('wda-host-build-')));
});

test('generic signing for another device or an expired profile falls back to the targeted build', async t => {
  const f = await buildFixture(t);
  const signal = new AbortController().signal;
  await f.prepareHostRunner(f.config, signal);
  f.profileDevices = ['different-device'];
  await assert.rejects(f.startNativeWda(f.config, device, { signal }), /fixture plist/);
  await fs.rm(f.existing, { recursive: true });
  f.profileDevices = [udid];
  f.profileExpiry = '2000-01-01T00:00:00Z';
  await assert.rejects(f.startNativeWda(f.config, device, { signal }), /fixture plist/);
  assert.equal(f.builds.length, 3);
  assert.deepEqual(f.readManifests, [path.join(f.existing, manifestName), path.join(f.existing, manifestName)]);
});

test('foreground fallback never consumes an unfinished optional build or waits for it', async t => {
  const f = await buildFixture(t);
  const staged = Promise.withResolvers();
  const release = Promise.withResolvers();
  const signal = new AbortController().signal;
  f.build = async (args, products) => {
    await writeProducts(products);
    if (!args.includes('generic/platform=iOS')) return 0;
    staged.resolve();
    await release.promise;
    return 1;
  };
  const background = f.prepareHostRunner(f.config, signal);
  try {
    await staged.promise;
    await assert.rejects(fs.stat(f.host), { code: 'ENOENT' });
    await assert.rejects(f.startNativeWda(f.config, device, { signal }), /fixture plist/);
    assert.deepEqual(f.readManifests, [path.join(f.existing, manifestName)]);
    assert.ok(f.builds[1].includes(`id=${udid}`));
    assert.ok(f.builds[1].includes('-allowProvisioningUpdates'));
  } finally {
    release.resolve();
    await assert.rejects(background, { code: 'wda_build_failed' });
  }
  assert.ok(!(await fs.readdir(f.root)).some(item => item.startsWith('wda-host-build-')));
});

test('device registration happens during explicit preparation and signing caches follow the selected team', async t => {
  const f = await buildFixture(t);
  const signal = new AbortController().signal;
  await f.prepareDeviceRunner(f.config, signal);
  const first = f.builds[0];
  assert.ok(first.includes('-allowProvisioningDeviceRegistration'));
  assert.ok(first.includes('-allowProvisioningUpdates'));
  const other = { ...f.config, development_team: 'PERSONAL01', wda_bundle_id: support.teamRunnerBundle('PERSONAL01') };
  await f.prepareDeviceRunner(other, signal);
  const second = f.builds[1];
  assert.ok(second.includes('DEVELOPMENT_TEAM=PERSONAL01'));
  assert.notEqual(first[first.indexOf('-derivedDataPath') + 1], second[second.indexOf('-derivedDataPath') + 1]);
  const project = await fs.readFile(path.join(second[second.indexOf('-project') + 1], 'project.pbxproj'), 'utf8');
  assert.equal(project, other.wda_bundle_id);
});

test('expired targeted profiles and profiles for another signing team are rebuilt', async t => {
  const f = await buildFixture(t);
  const signal = new AbortController().signal;
  await writeProducts(f.existing);
  f.profileExpiry = '2000-01-01T00:00:00Z';
  await assert.rejects(f.startNativeWda(f.config, device, { signal }), /fixture plist/);
  f.profileExpiry = '2099-01-01T00:00:00Z';
  f.profileTeam = 'OTHERTEAM1';
  await assert.rejects(f.startNativeWda(f.config, device, { signal }), /fixture plist/);
  assert.equal(f.builds.length, 2);
  assert.ok(f.builds.every(args => !args.includes('-allowProvisioningDeviceRegistration')));
});

test('aborted preparation stops the compiler in the supervisor group and discards staging products', async t => {
  const f = await buildFixture(t);
  const staged = Promise.withResolvers();
  const terminated = Promise.withResolvers();
  const controller = new AbortController();
  const signals = [];
  t.mock.method(process, 'kill', () => { assert.fail('host build attempted to signal a separate process group'); });
  f.onChildSignal = signal => { signals.push(signal); terminated.resolve(); };
  f.build = async (_args, products) => {
    await writeProducts(products);
    staged.resolve();
    await terminated.promise;
    return 0;
  };
  const prepared = f.prepareHostRunner(f.config, controller.signal);
  await staged.promise;
  controller.abort();
  await assert.rejects(prepared, { name: 'AbortError' });
  assert.deepEqual(signals, ['SIGTERM']);
  assert.deepEqual((await fs.readdir(f.root)).sort(), ['runtime']);
});
