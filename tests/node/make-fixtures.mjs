// Creates the test fixtures that are not in the specification's appendix, with the official SDK v2.1.0.
//
//   node tests/node/make-fixtures.mjs <path to kaspa-wasm32-sdk>/nodejs/kaspa/kaspa.js
//
// SDK: https://github.com/kaspanet/rusty-kaspa/releases/tag/v2.1.0
// The keys are the public test keys 1, 2 and 3 and the UTXO is made up. Never send funds to them.
// Signatures are randomized, so each run writes different, equally valid files.
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';

if (!process.argv[2]) throw new Error('usage: make-fixtures.mjs <path to the SDK nodejs kaspa.js>');
const sdk = createRequire(import.meta.url)(resolve(process.argv[2]));
const { Opcodes, PrivateKey, ScriptBuilder, Transaction } = sdk;
const fixture = (name) => new URL(`../fixtures/${name}.json`, import.meta.url);

const key = (n) => new PrivateKey(n.toString(16).padStart(64, '0'));
const xOnly = (k) => k.toPublicKey().toXOnlyPublicKey().toString();
const [REFUND, REDEEM, RECIPIENT] = [key(1), key(2), key(3)];

/** Hash time-locked contract: REDEEM can spend with the secret, REFUND after the lock time. */
function contract(secret) {
  return new ScriptBuilder()
    .addOp(Opcodes.OpIf)
    .addOp(Opcodes.OpSize).addData('20').addOp(Opcodes.OpEqualVerify)
    .addOp(Opcodes.OpSHA256).addData(sdk.sha256FromBinary(secret)).addOp(Opcodes.OpEqualVerify)
    .addData(xOnly(REDEEM)).addOp(Opcodes.OpCheckSig)
    .addOp(Opcodes.OpElse)
    .addLockTime(1800000000000n).addOp(Opcodes.OpCheckLockTimeVerify)
    .addData(xOnly(REFUND)).addOp(Opcodes.OpCheckSig)
    .addOp(Opcodes.OpEndIf);
}

function redeem(secret, { version, sigOpCount, computeBudget }) {
  const script = contract(secret);
  const scriptPublicKey = script.createPayToScriptHashScript();
  const outpoint = { transactionId: '11'.repeat(32), index: 0 };
  const tx = new Transaction({
    version,
    inputs: [{
      previousOutpoint: outpoint,
      signatureScript: '',
      sequence: 0n,
      sigOpCount,
      computeBudget,
      utxo: {
        address: sdk.addressFromScriptPublicKey(scriptPublicKey, 'testnet-10'),
        outpoint,
        amount: 10000000000n,
        scriptPublicKey,
        blockDaaScore: 1000n,
        isCoinbase: false,
      },
    }],
    outputs: [{ value: 9999631200n, scriptPublicKey: sdk.payToAddressScript(RECIPIENT.toAddress('testnet-10')) }],
    subnetworkId: '00'.repeat(20),
    lockTime: 0n,
    gas: 0n,
    payload: '',
  });
  // createInputSignature returns the signature as a ready-made push.
  const signature = sdk.createInputSignature(tx, 0, REDEEM);
  const unlock = signature + new ScriptBuilder().addData(secret).addOp(Opcodes.OpTrue).drain();
  // Assigning to tx.inputs[0] directly would only change a copy.
  const inputs = tx.inputs;
  inputs[0].signatureScript = script.encodePayToScriptHashSignatureScript(unlock);
  tx.inputs = inputs;
  tx.finalize();
  return tx.serializeToSafeJSON();
}

// Guard: the same code must reproduce the specification's fixture, apart from the signature.
const unsigned = (json) => {
  const tx = JSON.parse(json);
  tx.inputs[0].signatureScript = tx.inputs[0].signatureScript.slice(2 * 66);
  return tx;
};
const V0 = { version: 0, sigOpCount: 1, computeBudget: 0 };
assert.deepEqual(unsigned(redeem('42'.repeat(32), V0)), unsigned(readFileSync(fixture('redeem_valid'), 'utf8')));

const write = (name, json) => writeFileSync(fixture(name), json + '\n');
write('redeem_blocked_bytes_in_secret', redeem('a6d4'.repeat(16), V0));
write('redeem_v1_compute_budget', redeem('42'.repeat(32), { version: 1, sigOpCount: 0, computeBudget: 10 }));
