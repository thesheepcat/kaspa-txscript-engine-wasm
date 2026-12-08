# kaspa-txscript-engine-wasm

Runs the official Kaspa script engine (`TxScriptEngine`) in JavaScript through WebAssembly, with no node and no network. Give it a signed transaction together with the UTXOs it spends, and it tells you whether Kaspa's script rules would accept the spend.

The official Kaspa WASM SDK can build and sign scripts but does not expose the engine. This package fills that gap and is meant to be used next to the SDK. It embeds the unmodified `kaspa-txscript` 2.2.0 crate and matches SDK v2.1.0.

**A valid result does not mean that the network will accept the transaction now.** Read [What is not checked](#what-is-not-checked) first.

## Usage

Copy these files from `pkg/web` into your app (see [Build](#build), or download a release):

- `kaspa_txscript_engine.js`
- `kaspa_txscript_engine.d.ts`
- `kaspa_txscript_engine_bg.wasm`
- `kaspa_txscript_engine_bg.wasm.d.ts`

```ts
import initEngine, { validateTransaction } from './txscript-engine/kaspa_txscript_engine.js';

await initEngine();

let valid = false;
try {
  const report = validateTransaction(tx.serializeToSafeJSON()); // tx: Transaction from the official SDK
  valid = report.valid;
  if (!valid) console.warn(report.error?.code, report.error?.message);
} catch (e) {
  console.error('engine failure', e); // treat any exception as "not valid"
}
```

In Node.js, use `pkg/nodejs`. It needs no `init` call:

```js
const { validateTransaction } = require('./pkg/nodejs/kaspa_txscript_engine.js');
```

`initEngine()` loads the `.wasm` file that sits next to the `.js` file. That is the only request the package makes. In a page with a Content Security Policy, `script-src` must include `'wasm-unsafe-eval'`.

## API

| Function | Result |
|---|---|
| `validateTransaction(safeJson)` | A `ValidationReport`. `safeJson` is the exact output of `Transaction.serializeToSafeJSON()` |
| `disassembleScript(scriptHex)` | The script's opcodes as text. Throws on malformed input |
| `engineVersion()` | Version of the embedded `kaspa-txscript` crate |
| `bindingVersion()` | Version of this package |

```ts
interface ValidationReport {
  valid: boolean;               // true only if error is null
  transactionId: string | null; // recomputed from the contents
  feeSompi: string | null;      // inputs minus outputs
  inputs: { index: number; usedScriptUnits: string; allowedScriptUnits: string }[]; // stops at the first failure
  error: { code: ValidationErrorCode; message: string; inputIndex: number | null } | null;
}
```

64-bit integers are strings, because a JavaScript number cannot hold all of them. `message` is for logs, not for end users.

The generated `.d.ts` also lists classes that come from the Kaspa crates, such as `Address` and `NetworkId`. They are not part of this API. Do not mix them with the SDK's classes of the same name: objects cannot be shared between two WASM modules.

### Error codes

| Code | Meaning |
|---|---|
| `INVALID_JSON` | Not JSON, or a field is missing, has the wrong type or is out of range for its type. Also invalid hex in `id`, `transactionId`, `subnetworkId`, `scriptPublicKey` or `covenantId` |
| `INVALID_TRANSACTION` | Invalid hex in `signatureScript` or `payload`, or an invalid 64-bit number. No inputs or no outputs, the same UTXO spent twice, an output of 0, or amounts that overflow. An unknown transaction version, `sigOpCount`/`computeBudget` that do not fit the version, or inconsistent covenant data |
| `TX_ID_MISMATCH` | The `id` field differs from the recomputed ID |
| `SPEND_TOO_HIGH` | Outputs exceed inputs |
| `BLOCKED_OPCODE` | A script contains `OpZkPrecompile` (`0xa6`) or `OpChainblockSeqCommit` (`0xd4`), even in a branch that would not run |
| `SCRIPT_UNITS_EXCEEDED` | The script costs more than the input commits to |
| `LOCK_TIME` | The script's lock time is not satisfied by the transaction |
| `SCRIPT_FAILED` | Any other script failure: wrong secret, wrong signature, malformed script |

Invalid data is reported in `error`, never thrown. If the engine itself panics, the call throws a `WebAssembly.RuntimeError`. Treat any exception as "not valid".

`BLOCKED_OPCODE` is a limit of this package. The network may accept such a script.

## What is not checked

`valid: true` means that the transaction ID matches its contents, outputs do not exceed inputs, and every input script succeeds within the compute limit the input commits to. It does **not** prove any of the following, so your app has to cover them:

| Not checked | Why |
|---|---|
| The UTXO exists, is unspent, and has the given amount and script | Needs a node. The UTXO data is taken from the JSON as it is |
| A time-locked spend is already allowed | The engine compares the script's lock time with the transaction's `lockTime`, not with the current time. A refund can be `valid` days before the network accepts it |
| The fee is high enough | Mempool policy |
| `storageMass` is correct | Not a script rule |
| Relative lock times (`sequence`) and coinbase maturity | Need the current DAA score |
| Other transaction rules, such as size and count limits, the maximum coin supply, `gas` and `subnetworkId` | Not script rules |

If a UTXO's `scriptPublicKey` has an unknown version (anything but 0), Kaspa accepts the spend without running the script. So does this package: the result can be `valid` with no signature at all. Check the version if you handle UTXOs you did not create.

## Build

You need:

- Rust 1.95 or newer, with the WebAssembly target: `rustup target add wasm32-unknown-unknown`
- `wasm-pack` 0.13.0 or newer
- `clang`
- Node.js 22, for the smoke test

```sh
./build.sh                  # writes pkg/web and pkg/nodejs
cargo test --locked         # native tests
node tests/node/smoke.mjs   # tests pkg/nodejs
```

The first build needs the network to download crates and `wasm-pack`'s tools.

To publish a release, push a tag such as `v0.1.0`. CI attaches a zip of `pkg/` and its SHA-256 checksum to a GitHub release.

## Updating the engine

A Kaspa hard fork can change script rules, and an outdated engine could then give wrong answers. For each RustyKaspa release:

1. Compare the changes in `crypto/txscript` and `consensus/core`.
2. Update the pinned versions in `Cargo.toml` and `engineVersion()` in `src/lib.rs`.
3. In RustyKaspa's `consensus/src/processes/transaction_validator`, check the limit logic against `check_scripts` in `tx_validation_in_utxo_context.rs`, and `check_consensus_form` in `src/validate.rs` against `tx_validation_in_isolation.rs`.
4. Recreate the fixtures with the matching SDK and run all tests. `tests/node/make-fixtures.mjs` creates two of them; the others come from the appendix of the [specification](kaspa-txscript-engine-wasm.SPEC.md).

Do not use the Git tag `v2.1.0` of RustyKaspa as a dependency. It pins a yanked crate, so a new project cannot resolve it.

## License

[ISC](LICENSE). The package embeds code from [RustyKaspa](https://github.com/kaspanet/rusty-kaspa), also under the ISC license, Copyright (c) 2022-2024 Kaspa developers, and from other open-source crates listed in `Cargo.lock`.
