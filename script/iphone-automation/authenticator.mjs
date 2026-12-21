import { setTimeout as delay } from 'node:timers/promises';
import { AUTHENTICATOR_BUNDLE, AutomationError } from './support.mjs';

const ELEMENT_KEY = 'element-6066-11e4-a52e-4f735466cecf';
const FIELD_VERIFICATION_LIMIT_MS = 10000;
const PERMIT_MAX_AGE_MS = FIELD_VERIFICATION_LIMIT_MS;
const ALERT = "type == 'XCUIElementTypeAlert' AND visible == 1";

// Observed on a physical iPhone on 2026-11-17. The account is exposed as one
// accessibility group, labelled "<organization>, <email>". The organization's
// display name is not an account identifier and can vary between accounts.
const VERIFIED_LAYOUT = Object.freeze({
  bundle_id: AUTHENTICATOR_BUNDLE,
  evidence: 'Observed English Microsoft Authenticator number-matching form, 2026-11-17',
  headings: [
    { attribute: 'label', value: 'Approve this sign-in?' },
    { attribute: 'label', value: "Enter the number shown on the sign-in screen. Only approve if you're trying to sign in." },
  ],
  account_label_format: 'organization_email',
  number_field: { attribute: 'label', value: 'Enter the number shown to sign in.' },
  submit_button: { attribute: 'label', value: 'Approve' },
  empty_values: ['', null],
});

export function verifiedAuthenticatorLayout() {
  return VERIFIED_LAYOUT;
}

function failure(code) {
  return new AutomationError(code, 'The iPhone sign-in request could not be verified.');
}

function quoted(value) {
  return `'${value.replaceAll('\\', '\\\\').replaceAll("'", "\\'")}'`;
}

function exactSelector(type, attribute, value, insensitive = false) {
  return `type == ${quoted(type)} AND visible == 1 AND ${attribute} ==${insensitive ? '[c]' : ''} ${quoted(value)}`;
}

function accountSelector(layout, account) {
  if (layout.account_label_format === 'organization_email') {
    const suffix = quoted(`, ${account}`);
    return `type == 'XCUIElementTypeOther' AND visible == 1 AND label ENDSWITH[c] ${suffix} AND label !=[c] ${suffix}`;
  }
  return exactSelector('XCUIElementTypeStaticText', 'label', account, true);
}

function requireLayout(layout) {
  if (!layout || layout.bundle_id !== AUTHENTICATOR_BUNDLE
      || typeof layout.evidence !== 'string' || !layout.evidence.trim()
      || !Array.isArray(layout.headings) || layout.headings.length < 1 || layout.headings.length > 3
      || ![undefined, 'email', 'organization_email'].includes(layout.account_label_format)
      || !Array.isArray(layout.empty_values) || !layout.empty_values.includes('')) {
    throw failure('unsupported_authenticator_layout');
  }
  for (const selector of [...layout.headings, layout.number_field, layout.submit_button]) {
    if (!selector || !['label', 'name'].includes(selector.attribute)
        || typeof selector.value !== 'string' || selector.value.length < 1
        || selector.value.length > 128 || /[\x00-\x1f\x7f]/.test(selector.value)) {
      throw failure('unsupported_authenticator_layout');
    }
  }
  if (layout.empty_values.some(value => value !== null && (typeof value !== 'string' || value.length > 128))) {
    throw failure('unsupported_authenticator_layout');
  }
}

function elementId(value) {
  const id = value?.[ELEMENT_KEY];
  if (typeof id !== 'string' || !/^[a-zA-Z0-9_-]{1,128}$/.test(id)) throw failure('invalid_device_response');
  return id;
}

async function matches(session, predicates, signal) {
  const predicate = predicates.map(part => `(${part})`).join(' OR ');
  const values = await session.request('POST', '/elements', { using: '-ios predicate string', value: predicate }, signal);
  if (!Array.isArray(values) || values.length > 32) throw failure('ambiguous_authenticator_screen');
  return values.map(value => ({ id: elementId(value), type: value.type, enabled: value.enabled }));
}

// Each alternative has a distinct element type. Request alerts together with
// required controls: a failed lookup returning [] can never authorize an action.
async function controls(session, selectors, heading) {
  if (heading) {
    selectors.XCUIElementTypeStaticText = exactSelector('XCUIElementTypeStaticText', heading.attribute, heading.value);
  }
  const values = await matches(session, [ALERT, ...Object.values(selectors)]);
  if (values.some(item => item.type === 'XCUIElementTypeAlert')) return null;
  const found = new Map();
  for (const item of values) {
    if (typeof item.type !== 'string' || !Object.hasOwn(selectors, item.type)) throw failure('invalid_device_response');
    found.set(item.type, item);
  }
  // An unrelated screen may have multiple fields while we wait for the heading.
  if (heading && !found.has('XCUIElementTypeStaticText')) return found;
  if (found.size !== values.length) throw failure('ambiguous_authenticator_screen');
  return found;
}

async function unlocked(session) {
  if (await session.execute('mobile: isLocked') !== false) throw failure('phone_locked');
}

// Keep only the foreground bundle ID, never the app's name or process arguments.
async function previousAppBundle(session) {
  try {
    const { bundleId } = await session.execute('mobile: activeAppInfo', {}, AbortSignal.timeout(1500));
    if (typeof bundleId !== 'string' || bundleId.length > 255 || !/^[a-z0-9-]+(?:\.[a-z0-9-]+)+$/i.test(bundleId)) return null;
    const id = bundleId.toLowerCase();
    if (id === AUTHENTICATOR_BUNDLE || id === 'com.apple.springboard'
        || id.endsWith('.webdriveragentrunner') || id.endsWith('.xctrunner')) return null;
    return bundleId;
  } catch {
    // An unavailable foreground app should not prevent sign-in.
    return null;
  }
}

/** Navigation is optional and only runs after the desktop releases the request. */
export async function restorePreviousApp(session, layout, bundleId, signal) {
  const execute = (command, args = {}) => session.execute(command, args, signal);
  const stillInAuthenticator = async () => await execute('mobile: isLocked') === false
    && (await execute('mobile: activeAppInfo'))?.bundleId === AUTHENTICATOR_BUNDLE;
  const canLeave = async () => {
    if (!await stillInAuthenticator()) return false;
    const pending = await matches(session, [
      ALERT,
      exactSelector('XCUIElementTypeTextField', layout.number_field.attribute, layout.number_field.value),
      exactSelector('XCUIElementTypeButton', layout.submit_button.attribute, layout.submit_button.value),
    ], signal);
    return pending.length === 0;
  };
  if (!await canLeave()) return;

  // XCTest states 2 and 3 mean suspended or running in the background, 4 is foreground.
  // Never cold-launch an app that the user or iOS has closed.
  const state = bundleId ? await execute('mobile: queryAppState', { bundleId }).catch(() => null) : null;
  if (state === 4 || !await stillInAuthenticator()) return;
  if (state === 2 || state === 3) {
    try {
      await execute('mobile: activateApp', { bundleId });
      return;
    } catch {
      // A lost response can mean activation succeeded. Recheck before Home.
      if (!await canLeave() || !await stillInAuthenticator()) return;
    }
  }
  await execute('mobile: pressButton', { name: 'home' });
}

async function readFieldValue(session, field, layout) {
  const value = await session.request('GET', `/element/${field}/attribute/value`);
  // UIKit can expose an untouched field as null on some layouts.
  if (value === null ? !layout.empty_values.includes(null) : typeof value !== 'string' || value.length > 128) {
    throw failure('invalid_device_response');
  }
  return value;
}

/** Reads only the specific account/challenge controls; never requests page source. */
export async function observeNumberMatch(session, layout, account) {
  requireLayout(layout);
  await unlocked(session);
  const active = await session.execute('mobile: activeAppInfo');
  if (active?.bundleId !== AUTHENTICATOR_BUNDLE) return { kind: 'waiting', phase: 'waiting_for_authenticator' };
  // Keep the headings in distinct searches. Only a grouped account leaves
  // the static-text slot free in the exact field and button search.
  const accountType = layout.account_label_format === 'organization_email' ? 'XCUIElementTypeOther' : 'XCUIElementTypeStaticText';
  const headings = [...layout.headings];
  const finalHeading = accountType === 'XCUIElementTypeOther' && headings.length > 1 ? headings.pop() : undefined;
  const manual = { kind: 'waiting', phase: 'manual_confirmation_required' };
  const waiting = { kind: 'waiting', phase: 'waiting_for_number_request' };
  const ids = new Set();
  let fields;
  for (const [index, heading] of headings.entries()) {
    const last = index === headings.length - 1;
    fields = await controls(session, last ? {
      XCUIElementTypeTextField: "type == 'XCUIElementTypeTextField' AND visible == 1",
      XCUIElementTypeSecureTextField: "type == 'XCUIElementTypeSecureTextField' AND visible == 1",
    } : {}, heading);
    if (!fields) return manual;
    const title = fields.get('XCUIElementTypeStaticText');
    if (!title) return waiting;
    ids.add(title.id);
  }
  const field = fields.get('XCUIElementTypeTextField')?.id;
  if (fields.has('XCUIElementTypeSecureTextField') || (!field && !finalHeading)) throw failure('ambiguous_authenticator_screen');
  const group = await controls(session, {
    [accountType]: accountSelector(layout, account),
    XCUIElementTypeTextField: exactSelector('XCUIElementTypeTextField', layout.number_field.attribute, layout.number_field.value),
    XCUIElementTypeButton: exactSelector('XCUIElementTypeButton', layout.submit_button.attribute, layout.submit_button.value),
  }, finalHeading);
  if (!group) return manual;
  if (field && group.size === 0) throw failure('ambiguous_authenticator_screen');
  if (finalHeading && !group.has('XCUIElementTypeStaticText')) return waiting;
  const button = group.get('XCUIElementTypeButton');
  // The driver can report an empty result on a search error. Only diagnose
  // an account mismatch if the expected field and button are still present.
  if (!field || !button || field !== group.get('XCUIElementTypeTextField')?.id) {
    throw failure('ambiguous_authenticator_screen');
  }
  if (!group.has(accountType)) throw failure('account_mismatch');
  for (const item of group.values()) ids.add(item.id);
  if (ids.size !== headings.length + group.size) throw failure('ambiguous_authenticator_screen');
  if (typeof button.enabled !== 'boolean') throw failure('invalid_device_response');
  const value = await readFieldValue(session, field, layout);
  return { kind: 'number_match', field, submit: button.id, submitEnabled: button.enabled, value };
}

function sameControls(before, after) {
  return after.kind === 'number_match' && before.field === after.field && before.submit === after.submit;
}

async function verifyFieldBeforeEntry(session, layout, account) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(failure('field_verification_timeout')), FIELD_VERIFICATION_LIMIT_MS);
  });
  try {
    return await Promise.race([observeNumberMatch(session, layout, account), timeout]);
  } finally {
    clearTimeout(timer);
  }
}

/** A single attempt. Mutating operations are never automatically retried. */
export async function assistNumberMatch({ session: device, layout, request, authorize, onStatus = () => {}, onPreviousApp,
  onDiagnostics, signal, now = () => performance.now(), wait = milliseconds => delay(milliseconds, undefined, { signal }) }) {
  requireLayout(layout);
  const deadline = now() + request.expires_in_ms;
  const metrics = { appium_commands: 0, element_queries: 0 };
  let finished = false;
  const current = () => {
    // A read that lost the field timeout race must not start another search.
    if (finished || signal?.aborted) throw failure('cancelled');
    if (now() >= deadline) throw failure('challenge_expired');
  };
  // Only count operations within this attempt. Never retain their arguments or results.
  const session = {
    execute(...args) {
      current();
      metrics.appium_commands++;
      return device.execute(...args);
    },
    request(method, route, ...args) {
      current();
      metrics.appium_commands++;
      if (route === '/elements') metrics.element_queries++;
      return device.request(method, route, ...args);
    },
  };
  const measure = async (key, operation) => {
    const start = now();
    try { return await operation(); }
    finally { metrics[key] = (metrics[key] ?? 0) + (now() - start); }
  };
  const publish = () => onDiagnostics?.(Object.fromEntries(
    Object.entries(metrics).map(([name, value]) => [name, Math.round(value)])));
  const permit = async (action, key) => {
    current();
    await measure(key, () => authorize(action));
    current();
    return now();
  };
  const freshPermit = grantedAt => {
    current();
    if (now() - grantedAt > PERMIT_MAX_AGE_MS) throw failure('authorization_expired');
  };
  const waitForForm = async () => {
    metrics.form_checks = 0;
    metrics.form_retries = 0;
    metrics.retry_wait_ms = 0;
    for (;;) {
      current();
      metrics.form_checks++;
      const screen = await measure('form_check_ms', () => observeNumberMatch(session, layout, request.account));
      current();
      if (screen.kind === 'number_match') return screen;
      onStatus(screen.phase);
      metrics.form_retries++;
      await measure('retry_wait_ms', () => wait(300));
      if (metrics.form_retries === 1 || metrics.form_retries % 5 === 0) publish();
    }
  };

  try {
    await measure('open_lock_checks_ms', () => unlocked(session));
    const openPermit = await permit('open_authenticator', 'open_permit_ms');
    onPreviousApp?.(await measure('previous_app_ms', () => previousAppBundle(session)));
    await measure('open_lock_checks_ms', () => unlocked(session));
    freshPermit(openPermit);
    await measure('launch_ms', () => session.execute('mobile: launchApp', {
      bundleId: AUTHENTICATOR_BUNDLE, asAppUnderTest: true,
    }));
    publish();
    const screen = await measure('form_wait_ms', waitForForm);
    if (!layout.empty_values.includes(screen.value)) throw failure('number_field_not_empty');
    publish();

    const writePermit = await permit('enter_number', 'entry_permit_ms');
    const beforeWrite = await measure('field_check_ms', () => verifyFieldBeforeEntry(session, layout, request.account));
    current();
    if (now() - writePermit > FIELD_VERIFICATION_LIMIT_MS) throw failure('field_verification_timeout');
    if (!sameControls(screen, beforeWrite) || !layout.empty_values.includes(beforeWrite.value)) throw failure('screen_changed');
    publish();
    freshPermit(writePermit);
    onStatus('entering_number');
    await measure('entry_ms', () => session.request('POST', `/element/${beforeWrite.field}/value`, { text: request.number }));
    current();
    const writtenValue = await measure('readback_ms', () => readFieldValue(session, beforeWrite.field, layout));
    current();
    if (writtenValue !== request.number) throw failure('number_entry_unconfirmed');
    publish();

    const submitPermit = await permit('submit_number', 'submit_permit_ms');
    const beforeSubmit = await measure('final_check_ms', async () => {
      const confirmed = await observeNumberMatch(session, layout, request.account);
      current();
      if (!sameControls(beforeWrite, confirmed) || confirmed.value !== request.number || !confirmed.submitEnabled) {
        throw failure('screen_changed');
      }
      // The button may change while reading the field. Recheck it just before the click.
      const enabled = await session.request('GET', `/element/${confirmed.submit}/enabled`);
      if (typeof enabled !== 'boolean') throw failure('invalid_device_response');
      if (!enabled) throw failure('screen_changed');
      return confirmed;
    });
    publish();
    freshPermit(submitPermit);
    // Exactly one click. An ambiguous response is an error, never a reason to
    // retry approval. Face ID and all system alerts remain entirely manual.
    await measure('approve_ms', () => session.request('POST', `/element/${beforeSubmit.submit}/click`, {}));
    onStatus('complete_confirmation_on_iphone');
  } finally {
    finished = true;
    publish();
  }
}
