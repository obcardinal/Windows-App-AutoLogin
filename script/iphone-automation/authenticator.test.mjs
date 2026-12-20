import test from 'node:test';
import assert from 'node:assert/strict';
import { PassThrough } from 'node:stream';
import { AUTHENTICATOR_BUNDLE, AutomationError } from './support.mjs';
import { assistNumberMatch, observeNumberMatch, verifiedAuthenticatorLayout } from './authenticator.mjs';
import { runRequest } from './run-request.mjs';

// Synthetic selectors deliberately cannot match a real Authenticator screen.
const layout = { bundle_id: AUTHENTICATOR_BUNDLE, evidence: 'synthetic unit fixture',
  headings: [{ attribute: 'label', value: 'Synthetic number matching heading' }],
  number_field: { attribute: 'name', value: 'syntheticNumberInput' },
  submit_button: { attribute: 'name', value: 'syntheticSubmit' }, empty_values: [''] };
const request = () => ({ account: 'test@example.com', number: '42', expires_in_ms: 2000 });
const element = id => ({ 'element-6066-11e4-a52e-4f735466cecf': id });

function fixture() {
  const state = { locked: false, activeBundle: AUTHENTICATOR_BUNDLE, alerts: 0, headings: 1, accounts: 1,
    fields: 1, buttons: 1, enabled: true, field: 'number-field', submit: 'submit-button', value: '', writes: 0, clicks: 0,
    scripts: [], mutations: [], permits: [], statuses: [] };
  const session = {
    execute: async (script, args) => {
      state.scripts.push(script);
      state.beforeRead?.('execute', script);
      if (script === 'mobile: isLocked') return state.locked;
      if (script === 'mobile: activeAppInfo') return { bundleId: state.activeBundle };
      assert.equal(script, 'mobile: launchApp');
      assert.equal(args.bundleId, AUTHENTICATOR_BUNDLE);
      state.activeBundle = args.bundleId;
      state.mutations.push('open');
    },
    request: async (method, route, body) => {
      state.beforeRead?.(method, route);
      if (route === '/elements') {
        assert.equal(method, 'POST');
        assert.equal(body.using, '-ios predicate string');
        const predicate = body.value;
        let ids;
        if (predicate.includes("type == 'XCUIElementTypeAlert'")) {
          ids = Array(state.alerts).fill('alert');
          if (state.pendingControl && predicate.includes(state.pendingControl)) ids.push('pending');
        }
        else if (predicate.includes('Synthetic number matching heading')) ids = Array(state.headings).fill('heading');
        else if (predicate.includes('test@example.com')) {
          const suffix = ', test@example.com';
          const matching = state.accountLabel === undefined || (predicate.includes('ENDSWITH')
            ? state.accountLabel.endsWith(suffix) && state.accountLabel !== suffix
            : state.accountLabel === 'test@example.com');
          ids = matching ? Array(state.accounts).fill('account') : [];
          state.accountPredicate = predicate;
        }
        else if (predicate.includes('XCUIElementTypeSecureTextField')) ids = Array(state.fields).fill(state.field);
        else if (predicate.includes('syntheticNumberInput')) ids = [state.field];
        else if (predicate.includes('syntheticSubmit')) ids = Array(state.buttons).fill(state.submit);
        else assert.fail('Unexpected selector');
        return ids.map(element);
      }
      if (route === `/element/${state.field}/attribute/value`) return state.value;
      if (route === `/element/${state.submit}/enabled`) return state.enabled;
      if (route === `/element/${state.field}/value`) {
        assert.equal(method, 'POST');
        state.writes++;
        state.mutations.push('write');
        state.value = state.alterWrittenValue ? '99' : body.text;
        if (state.enableAfterInput) state.enabled = true;
        return null;
      }
      assert.equal(route, `/element/${state.submit}/click`);
      assert.equal(method, 'POST');
      state.clicks++;
      state.mutations.push('submit');
      if (state.clickFailure) throw new AutomationError('transport_failed', 'private server text');
      return null;
    },
  };
  const run = extras => assistNumberMatch({ session, layout, request: request(),
    authorize: async action => { state.permits.push(action); await state.onPermit?.(action); },
    onStatus: phase => state.statuses.push(phase), ...extras });
  return { state, session, run };
}

test('a missing UI profile is rejected before any phone mutation', async () => {
  const { state, run } = fixture();
  await assert.rejects(run({ layout: null }), { code: 'unsupported_authenticator_layout' });
  assert.deepEqual(state.mutations, []);
});

test('observed account group matches only the complete expected email after its delimiter', async () => {
  const profile = { ...layout, account_label_format: verifiedAuthenticatorLayout().account_label_format };
  const valid = fixture();
  valid.state.accountLabel = 'Synthetic Organization, test@example.com';
  await valid.run({ layout: profile });
  assert.equal(valid.state.clicks, 1);
  assert.ok(valid.state.accountPredicate.includes("type == 'XCUIElementTypeOther'"));

  for (const accountLabel of ['Synthetic Organization, another-test@example.com',
    'Synthetic Organization, test@example.com.evil', ', test@example.com',
    'Synthetic Organization test@example.com']) {
    const wrong = fixture();
    wrong.state.accountLabel = accountLabel;
    await assert.rejects(wrong.run({ layout: profile }), { code: 'account_mismatch' });
    assert.equal(wrong.state.writes, 0);
    assert.equal(wrong.state.clicks, 0);
  }
});

test('matching request requires separate permits and submits exactly once, leaving Face ID manual', async () => {
  const { state, run } = fixture();
  await run();
  assert.deepEqual(state.permits, ['open_authenticator', 'enter_number', 'submit_number']);
  assert.deepEqual(state.mutations, ['open', 'write', 'submit']);
  assert.equal(state.clicks, 1);
  assert.equal(state.statuses.at(-1), 'complete_confirmation_on_iphone');
  assert.ok(state.scripts.every(value => ['mobile: isLocked', 'mobile: activeAppInfo', 'mobile: launchApp'].includes(value)));
});

test('locked or unknown lock state never launches Authenticator', async () => {
  for (const locked of [true, null, undefined]) {
    const { state, run } = fixture();
    state.locked = locked;
    await assert.rejects(run(), { code: 'phone_locked' });
    assert.deepEqual(state.mutations, []);
  }
});

test('wrong account, multiple fields or multiple submit buttons cannot receive a number', async () => {
  for (const change of [{ accounts: 0 }, { accounts: 2 }, { fields: 2 }, { buttons: 2 }]) {
    const { state, run } = fixture();
    Object.assign(state, change);
    await assert.rejects(run(), error => ['account_mismatch', 'ambiguous_authenticator_screen'].includes(error.code));
    assert.equal(state.writes, 0);
    assert.equal(state.clicks, 0);
  }
});

test('background app and alerts are wait states, never automatic acceptance', async () => {
  const { state, session } = fixture();
  state.activeBundle = 'com.apple.springboard';
  assert.deepEqual(await observeNumberMatch(session, layout, request().account), { kind: 'waiting', phase: 'waiting_for_authenticator' });
  state.activeBundle = AUTHENTICATOR_BUNDLE;
  state.alerts = 1;
  assert.deepEqual(await observeNumberMatch(session, layout, request().account), { kind: 'waiting', phase: 'manual_confirmation_required' });
  assert.deepEqual(state.mutations, []);
});

test('screen and account are checked again after parent permission, before entering a number', async () => {
  const { state, run } = fixture();
  state.onPermit = action => { if (action === 'enter_number') state.accounts = 0; };
  await assert.rejects(run(), { code: 'account_mismatch' });
  assert.equal(state.writes, 0);
  assert.equal(state.clicks, 0);
});

test('preexisting text and unconfirmed input are never submitted', async () => {
  const first = fixture();
  first.state.value = '99';
  await assert.rejects(first.run(), { code: 'number_field_not_empty' });
  assert.equal(first.state.writes, 0);
  const second = fixture();
  second.state.alterWrittenValue = true;
  await assert.rejects(second.run(), { code: 'number_entry_unconfirmed' });
  assert.equal(second.state.clicks, 0);
});

test('only the written field is read back before requesting the submit permit', async () => {
  const { state, run } = fixture();
  const reads = [];
  state.beforeRead = (method, route) => {
    if (state.writes === 1 && !state.permits.includes('submit_number')) reads.push([method, route]);
  };
  await run();
  assert.deepEqual(reads, [['GET', '/element/number-field/attribute/value']]);
});

test('a stale field during readback stops before the submit permit', async () => {
  const { state, run } = fixture();
  state.beforeRead = (method, route) => {
    if (state.writes && method === 'GET' && route === '/element/number-field/attribute/value') {
      throw new AutomationError('screen_changed', 'stale field');
    }
  };
  await assert.rejects(run(), { code: 'screen_changed' });
  assert.deepEqual(state.permits, ['open_authenticator', 'enter_number']);
  assert.deepEqual(state.mutations, ['open', 'write']);
});

test('readback rejects a malformed field value before the submit permit', async () => {
  const { state, run } = fixture();
  state.beforeRead = () => { if (state.writes) state.value = 42; };
  await assert.rejects(run(), { code: 'invalid_device_response' });
  assert.deepEqual(state.permits, ['open_authenticator', 'enter_number']);
  assert.deepEqual(state.mutations, ['open', 'write']);
});

test('final verification rejects replacement controls even with the same number', async () => {
  for (const replacement of [{ field: 'new-field' }, { submit: 'new-button' }]) {
    const { state, run } = fixture();
    state.onPermit = action => {
      if (action === 'submit_number') Object.assign(state, replacement);
    };
    await assert.rejects(run(), { code: 'screen_changed' });
    assert.deepEqual(state.mutations, ['open', 'write']);
  }
});

test('a null empty-field value requires an observed profile and becomes the exact number after entry', async () => {
  const allowed = fixture();
  allowed.state.value = null;
  await allowed.run({ layout: { ...layout, empty_values: ['', null] } });
  assert.equal(allowed.state.writes, 1);
  assert.equal(allowed.state.clicks, 1);

  const unknown = fixture();
  unknown.state.value = null;
  await assert.rejects(unknown.run(), { code: 'invalid_device_response' });
  assert.equal(unknown.state.writes, 0);
  assert.equal(unknown.state.clicks, 0);
});

test('submit may start disabled, but must be enabled immediately before clicking', async () => {
  const first = fixture();
  first.state.enabled = false;
  first.state.enableAfterInput = true;
  await first.run();
  assert.equal(first.state.writes, 1);
  assert.equal(first.state.clicks, 1);

  const second = fixture();
  second.state.onPermit = action => { if (action === 'submit_number') second.state.enabled = false; };
  await assert.rejects(second.run(), { code: 'screen_changed' });
  assert.equal(second.state.clicks, 0);

  const third = fixture();
  third.state.enabled = null;
  await assert.rejects(third.run(), { code: 'invalid_device_response' });
  assert.equal(third.state.writes, 0);
});

test('cancellation before submit and stale parent permissions prevent the click', async () => {
  const first = fixture();
  const controller = new AbortController();
  first.state.onPermit = action => { if (action === 'submit_number') controller.abort(); };
  await assert.rejects(first.run({ signal: controller.signal }), { code: 'cancelled' });
  assert.equal(first.state.clicks, 0);
  const second = fixture();
  let clock = 0;
  second.state.onPermit = action => {
    if (action === 'submit_number') second.state.beforeRead = () => {
      clock += 10001;
      second.state.beforeRead = null;
    };
  };
  await assert.rejects(second.run({ request: { ...request(), expires_in_ms: 120000 }, now: () => clock }), { code: 'authorization_expired' });
  assert.equal(second.state.clicks, 0);
});

function delayedFieldCheck(duration, onCheck) {
  const { state, run } = fixture();
  let clock = 0;
  state.onPermit = action => {
    if (action === 'enter_number') {
      state.beforeRead = () => {
        clock += duration;
        state.beforeRead = null;
        onCheck?.(state);
      };
    }
  };
  return { state, run: () => run({ now: () => clock, request: { ...request(), expires_in_ms: 120000 } }) };
}

test('a field check lasting up to ten seconds still enters and approves exactly once', async () => {
  for (const duration of [2000, 2001, 5100, 10000]) {
    const { state, run } = delayedFieldCheck(duration);
    await run();
    assert.deepEqual(state.permits, ['open_authenticator', 'enter_number', 'submit_number']);
    assert.deepEqual(state.mutations, ['open', 'write', 'submit']);
    assert.equal(state.statuses.at(-1), 'complete_confirmation_on_iphone');
  }
  const expired = delayedFieldCheck(10001);
  await assert.rejects(expired.run(), { code: 'field_verification_timeout' });
  assert.deepEqual(expired.state.mutations, ['open']);
});

test('slow entry stops if the phone screen changes or the request is cancelled', async () => {
  for (const [change, code] of [
    [state => { state.accounts = 0; }, 'account_mismatch'],
    [state => { state.value = 'already filled'; }, 'screen_changed'],
    [state => { state.locked = true; }, 'phone_locked'],
    [state => { state.activeBundle = 'com.apple.springboard'; }, 'screen_changed'],
    [() => { throw new AutomationError('cancelled', 'cancelled'); }, 'cancelled'],
  ]) {
    const { state, run } = delayedFieldCheck(4500, change);
    await assert.rejects(run(), { code });
    assert.deepEqual(state.mutations, ['open']);
  }
});

test('the separate pre-approval check also permits up to ten seconds and rejects account changes', async () => {
  for (const duration of [2001, 10000]) {
    const { state, run } = fixture();
    let clock = 0;
    state.onPermit = action => {
      if (action === 'submit_number') state.beforeRead = () => {
        clock += duration;
        state.beforeRead = null;
      };
    };
    await run({ now: () => clock, request: { ...request(), expires_in_ms: 120000 } });
    assert.equal(state.clicks, 1);
  }
  const { state, run } = fixture();
  state.onPermit = action => { if (action === 'submit_number') state.accounts = 0; };
  await assert.rejects(run(), { code: 'account_mismatch' });
  assert.equal(state.writes, 1);
  assert.equal(state.clicks, 0);
});

test('a field read that hangs for ten seconds cannot write when it eventually returns', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { state, session, run } = fixture();
  const blocked = Promise.withResolvers();
  const release = Promise.withResolvers();
  const original = session.execute;
  state.onPermit = action => {
    if (action === 'enter_number') {
      session.execute = async (...args) => {
        blocked.resolve();
        await release.promise;
        return original(...args);
      };
    }
  };
  const attempt = run({ request: { ...request(), expires_in_ms: 120000 } });
  await blocked.promise;
  t.mock.timers.tick(10000);
  await assert.rejects(attempt, { code: 'field_verification_timeout' });
  release.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(state.mutations, ['open']);
});

test('ambiguous network failure after approval click is not retried', async () => {
  const { state, run } = fixture();
  state.clickFailure = true;
  await assert.rejects(run(), { code: 'transport_failed' });
  assert.equal(state.clicks, 1);
});

// Exercise the real protocol and screen logic together, with no device or server.
const previous = 'org.example.PreviousApp';
async function phoneAttempt({ initial = previous, appState = 3, finish = true, clickFailure = false,
  afterSubmit, activate, query, snapshotFailure = false } = {}) {
  const { state, session } = fixture();
  state.activeBundle = initial;
  state.clickFailure = clickFailure;
  const input = new PassThrough();
  const output = new PassThrough();
  const messages = [];
  const events = state.mutations;
  const execute = session.execute;
  session.execute = async (script, args, signal) => {
    signal?.throwIfAborted();
    if (script === 'mobile: activeAppInfo' && !events.length && snapshotFailure) throw new Error(previous);
    if (script === 'mobile: queryAppState') {
      events.push(['query', args]);
      return query ? query(signal, state) : appState;
    }
    if (script === 'mobile: activateApp') {
      events.push(['activate', args]);
      return activate?.(state);
    }
    if (script === 'mobile: pressButton') {
      events.push(['press', args]);
      return;
    }
    return execute(script, args);
  };
  session.close = async () => { events.push('close'); };
  output.on('data', line => {
    const message = JSON.parse(line);
    messages.push(message);
    if (message.type === 'authorize') input.write(JSON.stringify({ permit: message.sequence }) + '\n');
    if (message.type === 'submitted') {
      events.push('submitted');
      if (!finish) return input.end();
      afterSubmit?.(state);
      events.push('finish');
      input.write('{"finish":true}\n');
    }
  });
  const result = runRequest({ input, output, layout, sessionFactory: async () => session });
  input.write(JSON.stringify({ ...request(), version: 1 }) + '\n');
  const status = await result;
  assert.ok(!JSON.stringify(messages).includes(previous));
  assert.equal(state.clicks, 1);
  if (clickFailure || !finish) {
    assert.equal(status, 1);
    assert.equal(messages.at(-1).code, clickFailure ? 'transport_failed' : 'parent_disconnected');
  } else {
    assert.equal(status, 0);
    assert.deepEqual(messages.at(-1), { type: 'closed' });
  }
  return events;
}

const finished = ['open', 'write', 'submit', 'submitted', 'finish'];
const queryPrevious = ['query', { bundleId: previous }];
const activatePrevious = ['activate', { bundleId: previous }];
const home = ['press', { name: 'home' }];

test('only after desktop finish does the helper resume the original suspended or background app', async () => {
  for (const appState of [2, 3]) {
    assert.deepEqual(await phoneAttempt({ appState }), [...finished, queryPrevious, activatePrevious, 'close']);
  }
});

test('Home replaces an absent, invalid, system, or no longer running previous app', async () => {
  for (const initial of [null, '', 'not/an/app', 'com.apple.springboard', AUTHENTICATOR_BUNDLE,
    'test.WebDriverAgentRunner', 'test.WebDriverAgentRunner.xctrunner']) {
    assert.deepEqual(await phoneAttempt({ initial }), [...finished, home, 'close']);
  }
  for (const appState of [0, 1]) {
    assert.deepEqual(await phoneAttempt({ appState }), [...finished, queryPrevious, home, 'close']);
  }
  assert.deepEqual(await phoneAttempt({ snapshotFailure: true }), [...finished, home, 'close']);
  const missing = async () => { throw new Error(previous); };
  assert.deepEqual(await phoneAttempt({ query: missing }), [...finished, queryPrevious, home, 'close']);
});

test('leave a manual switch, lock, or outstanding confirmation alone', async () => {
  for (const change of [{ activeBundle: 'org.example.Other' }, { activeBundle: 'com.apple.springboard' },
    { locked: true }, { locked: null }, { alerts: 1 }, { pendingControl: 'syntheticSubmit' },
    { pendingControl: 'syntheticNumberInput' }]) {
    const afterSubmit = state => Object.assign(state, change);
    assert.deepEqual(await phoneAttempt({ afterSubmit }), [...finished, 'close']);
    assert.deepEqual(await phoneAttempt({ initial: null, afterSubmit }), [...finished, 'close']);
  }
  const query = (_signal, state) => { state.activeBundle = 'org.example.Other'; return 3; };
  assert.deepEqual(await phoneAttempt({ query }), [...finished, queryPrevious, 'close']);
});

test('failed activation falls back to Home only while Authenticator is still foreground', async () => {
  for (const activeBundle of [AUTHENTICATOR_BUNDLE, previous, 'org.example.Other']) {
    const activate = state => { state.activeBundle = activeBundle; throw new Error(previous); };
    const fallback = activeBundle === AUTHENTICATOR_BUNDLE ? [home] : [];
    assert.deepEqual(await phoneAttempt({ activate }), [...finished, queryPrevious, activatePrevious, ...fallback, 'close']);
  }
});

test('an ambiguous click or disconnect before finish never navigates', async () => {
  assert.deepEqual(await phoneAttempt({ clickFailure: true }), ['open', 'write', 'submit', 'close']);
  assert.deepEqual(await phoneAttempt({ finish: false }), ['open', 'write', 'submit', 'submitted', 'close']);
});

test('the return deadline interrupts a stalled query without failing submission or delaying cleanup', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const query = signal => new Promise((_resolve, reject) => {
    signal.addEventListener('abort', () => reject(new Error(previous)), { once: true });
    t.mock.timers.tick(4000);
  });
  assert.deepEqual(await phoneAttempt({ query }), [...finished, queryPrevious, 'close']);
});
