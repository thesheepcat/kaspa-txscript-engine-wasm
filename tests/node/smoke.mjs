// Tests the built package in pkg/nodejs. Run ./build.sh first.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { createRequire } from 'node:module';
import test from 'node:test';

const engine = createRequire(import.meta.url)('../../pkg/nodejs/kaspa_txscript_engine.js');
const fixtures = new URL('../fixtures/', import.meta.url);
const read = (name) => readFileSync(new URL(name, fixtures), 'utf8');

const EXPECTED = {
  'redeem_valid.json': null,
  'refund_valid.json': null,
  'redeem_blocked_bytes_in_secret.json': null,
  'redeem_v1_compute_budget.json': null,
  'redeem_wrong_secret.json': 'SCRIPT_FAILED',
  'refund_early.json': 'LOCK_TIME',
  'zk_blocked.json': 'BLOCKED_OPCODE',
};

/** Applies a change to the valid fixture and returns the error code. */
function mutate(change) {
  const tx = JSON.parse(read('redeem_valid.json'));
  change(tx);
  const report = engine.validateTransaction(JSON.stringify(tx));
  assert.equal(report.valid, report.error === null);
  return report.error?.code;
}

test('every fixture gives the same result as the native tests', () => {
  assert.deepEqual(readdirSync(fixtures).sort(), Object.keys(EXPECTED).sort());
  for (const [name, code] of Object.entries(EXPECTED)) {
    const report = engine.validateTransaction(read(name));
    assert.equal(report.error?.code ?? null, code, name);
    assert.equal(report.valid, code === null, name);
  }
});

test('the report has the documented shape', () => {
  assert.deepEqual(engine.validateTransaction(read('redeem_valid.json')), {
    valid: true,
    transactionId: '3f8658d90efc5dc426ad0c09e847926da9a292face0ff6d881eaeb51d8713a47',
    feeSompi: '368800',
    inputs: [{ index: 0, usedScriptUnits: '100335', allowedScriptUnits: '109999' }],
    error: null,
  });
  const { error, ...rest } = engine.validateTransaction('{');
  assert.deepEqual(rest, { valid: false, transactionId: null, feeSompi: null, inputs: [] });
  assert.deepEqual({ ...error, message: typeof error.message }, { code: 'INVALID_JSON', message: 'string', inputIndex: null });
});

test('tampering and malformed input are reported', () => {
  assert.equal(mutate((tx) => (tx.outputs[0].value = '1')), 'TX_ID_MISMATCH');
  assert.equal(mutate((tx) => (tx.inputs[0].utxo.amount = '20000000000')), 'SCRIPT_FAILED');
  assert.equal(mutate((tx) => (tx.inputs[0].utxo.amount = '5')), 'SPEND_TOO_HIGH');
  assert.equal(mutate((tx) => (tx.inputs[0].sigOpCount = 0)), 'SCRIPT_UNITS_EXCEEDED');
  assert.equal(mutate((tx) => (tx.lockTime = '-1')), 'INVALID_TRANSACTION');
  assert.equal(mutate((tx) => (tx.inputs[0].computeBudget = 1)), 'INVALID_TRANSACTION');
});

// Kaspa's crates have wasm32-only deserializers that read a number as a raw pointer, so native tests cannot cover this.
test('a value of the wrong type never throws, in any field', () => {
  const wrong = [0, 5, 8, 1024, 1048576, 4294967295, -1, 1.5, true, [], {}, { version: 'zz', script: '00' }, { version: 0, script: 1 }, 'zz', 'é'];
  const skip = new Set(['address']); // not read by this package
  const visit = (node, path = []) =>
    Object.entries(node).flatMap(([k, v]) => [
      ...(skip.has(k) ? [] : [[...path, k]]),
      ...(v && typeof v === 'object' ? visit(v, [...path, k]) : []),
    ]);
  const base = JSON.parse(read('redeem_valid.json'));
  base.outputs[0].covenant = { authorizingInput: 0, covenantId: '22'.repeat(32) };
  const paths = visit(base);
  assert.ok(paths.length > 25);
  for (const path of paths) {
    for (const value of wrong) {
      const tx = structuredClone(base);
      path.slice(0, -1).reduce((node, k) => node[k], tx)[path.at(-1)] = value;
      const report = engine.validateTransaction(JSON.stringify(tx));
      assert.equal(report.valid, false, `${path.join('.')} = ${JSON.stringify(value)}`);
      if (path.at(-1) === 'scriptPublicKey') assert.equal(report.error.code, 'INVALID_JSON');
    }
  }
  assert.equal(engine.validateTransaction(read('redeem_valid.json')).valid, true);
});

test('disassembleScript', () => {
  const { signatureScript } = JSON.parse(read('redeem_valid.json')).inputs[0];
  const text = engine.disassembleScript(signatureScript.slice(signatureScript.indexOf('6382')));
  assert.match(text, /OpSHA256/);
  assert.match(text, /OpCheckLockTimeVerify/);
  assert.throws(() => engine.disassembleScript('zz'));
  assert.throws(() => engine.disassembleScript('20ff')); // push without its data
});

test('versions', () => {
  const manifest = JSON.parse(readFileSync(new URL('../../pkg/nodejs/package.json', import.meta.url), 'utf8'));
  assert.equal(engine.engineVersion(), '2.2.0');
  assert.equal(engine.bindingVersion(), manifest.version);
});
