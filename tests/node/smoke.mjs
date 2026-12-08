// Tests the built package in pkg/nodejs. Run ./build.sh first.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { createRequire } from 'node:module';
import test from 'node:test';

const pkg = createRequire(import.meta.url)('../../pkg/nodejs/kaspa_txscript_engine.js');
const { TxScriptEngine } = pkg;
const fixtures = new URL('../fixtures/', import.meta.url);
const read = (name) => readFileSync(new URL(name, fixtures), 'utf8').trim();
const NETWORK_LIMIT = 109999n;

/** Runs `f` and returns the error code, or null. A Rust panic has no code and fails the test. */
function codeOf(f) {
  try {
    f();
    return null;
  } catch (e) {
    assert.ok(e instanceof Error && typeof e.code === 'string', `crash: ${e}`);
    return e.code;
  }
}

test('every fixture gives the same result as the native tests', () => {
  const expected = {
    'redeem_valid.json': [null, 100335n, 1],
    'refund_valid.json': [null, 100270n, 1],
    'redeem_blocked_bytes_in_secret.json': [null, 100335n, 1],
    'redeem_v1_compute_budget.json': [null, 100335n, 1],
    'redeem_wrong_secret.json': ['VerifyError', 334n, 0],
    'refund_early.json': ['UnsatisfiedLockTime', 269n, 0],
  };
  const others = ['groth16_script.hex', 'zk_without_proof.json'];
  assert.deepEqual(readdirSync(fixtures).sort(), [...Object.keys(expected), ...others].sort());
  for (const [name, result] of Object.entries(expected)) {
    for (const vm of [
      TxScriptEngine.fromTransactionInput(read(name), 0),
      TxScriptEngine.fromTransactionInputWithScriptUnitsLimit(read(name), 0, NETWORK_LIMIT),
    ]) {
      assert.deepEqual([codeOf(() => vm.execute()), vm.usedScriptUnits(), vm.usedSigOps()], result, name);
      vm.free();
    }
  }
  assert.ok(codeOf(() => TxScriptEngine.fromTransactionInput(read('zk_without_proof.json'), 0).execute()));
  TxScriptEngine.fromScript(read('groth16_script.hex')).execute(); // a zero-knowledge proof from Kaspa's tests
});

test('limits, flags and argument types', () => {
  const json = read('redeem_valid.json');
  const limited = (limit) => codeOf(() => TxScriptEngine.fromTransactionInputWithScriptUnitsLimit(json, 0, limit).execute());
  assert.equal(limited(100334n), 'ExceededCommittedScriptUnits');
  assert.equal(limited(100334), 'ExceededCommittedScriptUnits');
  assert.equal(limited(100335), null);
  assert.equal(limited(2n ** 64n - 1n), null);
  for (const bad of [-1, -1n, 1.5, NaN, 2n ** 64n, 2 ** 60, '5', null, undefined, {}]) assert.equal(limited(bad), 'InvalidArgument', String(bad));

  const vm = TxScriptEngine.fromTransactionInput(json, 0, { sigopScriptUnits: 7n });
  vm.execute();
  assert.equal(vm.usedScriptUnits(), 342n);
  for (const flags of [undefined, null, {}]) new TxScriptEngine(flags).free();
  for (const flags of [5, { sigopScriptUnits: 'x' }]) assert.equal(codeOf(() => new TxScriptEngine(flags)), 'InvalidArgument');

  TxScriptEngine.fromScript(new Uint8Array([0x51])).execute();
  for (const bad of ['zz', '5', 5, null, undefined, [0x51]]) assert.equal(codeOf(() => TxScriptEngine.fromScript(bad)), 'InvalidArgument');
  assert.equal(codeOf(() => TxScriptEngine.fromTransactionInput(json, 1)), 'InvalidArgument');
});

test('standalone scripts, single opcodes, stacks and log', () => {
  const vm = TxScriptEngine.fromScript('515293'); // 1 + 2
  vm.withOpcodeExecutionLogBuffer();
  assert.deepEqual(vm.executeAndReturnStacks(), { dstack: ['03'], astack: [] });
  assert.match(vm.opcodeExecutionLog(), /^Executing opcode: .*\n.*\n.*OpAdd.*\n$/);
  assert.equal(codeOf(() => vm.stacks()), 'EngineConsumed');
  assert.equal(codeOf(() => TxScriptEngine.fromScriptWithScriptUnitsLimit('02abcd7675', 1n).execute()), 'ExceededCommittedScriptUnits');

  const steps = new TxScriptEngine();
  for (const opcode of ['02abcd', '51', new Uint8Array([0x6b]), '00', '63']) steps.executeOpcode(opcode);
  assert.deepEqual(steps.stacks(), { dstack: ['abcd'], astack: ['01'] });
  assert.equal(steps.isExecuting(), false);
  assert.equal(codeOf(() => steps.executeOpcode('5151')), 'InvalidArgument');
});

// Kaspa's crates have wasm32-only deserializers that read a number as a raw pointer, so native tests cannot cover this.
test('a JSON value of the wrong type never crashes the module', () => {
  const wrong = [0, 5, 8, 1024, 1048576, 4294967295, -1, 1.5, true, [], {}, { version: 'zz', script: '00' }, { version: 0, script: 1 }, 'zz', 'é'];
  const ignored = new Set(['id', 'address']);
  const visit = (node, path = []) =>
    Object.entries(node).flatMap(([k, v]) => [
      ...(ignored.has(k) ? [] : [[...path, k]]),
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
      const code = codeOf(() => TxScriptEngine.fromTransactionInput(JSON.stringify(tx), 0).execute());
      assert.ok(code, `${path.join('.')} = ${JSON.stringify(value)}`);
      if (path.at(-1) === 'scriptPublicKey') assert.equal(code, 'InvalidArgument');
    }
  }
});

test('no opcode crashes the module, whatever is on the stack', () => {
  const stackItems = ['00', '51', '4f', '60', '0120', '0121', '02ffff', '08ffffffffffffffff', '08ffffffffffffff7f', '20' + 'ab'.repeat(32), '41' + '01'.repeat(65)];
  const sources = [() => new TxScriptEngine(), () => TxScriptEngine.fromTransactionInput(read('redeem_v1_compute_budget.json'), 0)];
  for (const create of sources) {
    for (let op = 0; op < 256; op++) {
      const data = op >= 1 && op <= 75 ? 'ab'.repeat(op) : { 0x4c: '01ab', 0x4d: '0100ab', 0x4e: '01000000ab' }[op] ?? '';
      const opcode = op.toString(16).padStart(2, '0') + data;
      for (const a of [null, ...stackItems]) {
        for (const b of [null, ...stackItems]) {
          const vm = create();
          for (const item of [a, a, b, b]) if (item) vm.executeOpcode(item);
          assert.notEqual(codeOf(() => vm.executeOpcode(opcode)), 'InvalidArgument');
          vm.free();
        }
      }
    }
  }
});

test('disassembleScript', () => {
  const { signatureScript } = JSON.parse(read('redeem_valid.json')).inputs[0];
  const text = pkg.disassembleScript(signatureScript.slice(signatureScript.indexOf('6382')));
  assert.match(text, /OpSHA256/);
  assert.match(text, /OpCheckLockTimeVerify/);
  assert.throws(() => pkg.disassembleScript('zz'));
  assert.throws(() => pkg.disassembleScript('20ff')); // push without its data
});

test('versions', () => {
  const manifest = JSON.parse(readFileSync(new URL('../../pkg/nodejs/package.json', import.meta.url), 'utf8'));
  assert.equal(pkg.engineVersion(), '2.2.0');
  assert.equal(pkg.bindingVersion(), manifest.version);
});
