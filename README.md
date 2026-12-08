# kaspa-txscript-engine-wasm

WebAssembly bindings for `TxScriptEngine`, the official Kaspa script engine. It runs Kaspa scripts in JavaScript, with no node and no network.

The official Kaspa WASM SDK can build and sign scripts but does not expose the engine. This package fills that gap and is meant to be used next to the SDK. It embeds the unmodified `kaspa-txscript` 2.2.0 crate and reads transactions from SDK v2.1.0. Every public method of the Rust `TxScriptEngine` is available, under the same name in camel case.

**The engine runs the script of one input. It does not validate a transaction.** If you rely on the result, read [Checking a whole transaction](#checking-a-whole-transaction).

## Usage

Copy these files from `pkg/web` into your app (see [Build](#build), or download a release):

- `kaspa_txscript_engine.js`
- `kaspa_txscript_engine.d.ts`
- `kaspa_txscript_engine_bg.wasm`
- `kaspa_txscript_engine_bg.wasm.d.ts`

```ts
import initEngine, { TxScriptEngine } from './txscript-engine/kaspa_txscript_engine.js';

await initEngine();

// tx: a signed Transaction from the official SDK. 109999n is the network's limit for sigOpCount 1, see below.
const vm = TxScriptEngine.fromTransactionInputWithScriptUnitsLimit(tx.serializeToSafeJSON(), 0, 109999n);
try {
  vm.execute(); // throws if the script fails
} catch (e) {
  console.warn(e.code, e.message); // for example "UnsatisfiedLockTime"
} finally {
  vm.free();
}
```

In Node.js, use `pkg/nodejs`. It needs no `init` call:

```js
const { TxScriptEngine } = require('./pkg/nodejs/kaspa_txscript_engine.js');
```

`initEngine()` loads the `.wasm` file that sits next to the `.js` file. That is the only request the package makes. In a page with a Content Security Policy, `script-src` must include `'wasm-unsafe-eval'`.

## API

Scripts are hex strings or `Uint8Array`. Script units are `bigint`; arguments can also be a `number`. `safeJson` is the output of `Transaction.serializeToSafeJSON()`, which includes the UTXO of each input.

| `TxScriptEngine` member | Purpose |
|---|---|
| `new TxScriptEngine(flags?)` | An engine without a script, for `executeOpcode` |
| `fromTransactionInput(safeJson, inputIndex, flags?)` | Runs one input, **without a limit** |
| `fromTransactionInputWithScriptUnitsLimit(safeJson, inputIndex, scriptUnitsLimit, flags?)` | Runs one input with a limit, as the network does |
| `fromScript(script, flags?)` | Runs a script without a transaction. Signature checks and other opcodes that need a transaction fail |
| `fromScriptWithScriptUnitsLimit(script, scriptUnitsLimit, flags?)` | The same with a limit |
| `execute()` | Runs the whole script and throws if it fails. Success removes the final result from the stack |
| `executeAndReturnStacks()` | Runs the whole script and returns the final stacks. It does **not** check that the result is true. The engine cannot be used afterwards, except to read the log |
| `executeOpcode(opcode)` | Runs one opcode, together with the data it pushes: `"51"` or `"02abcd"` |
| `stacks()` | `{ dstack, astack }` as hex, bottom first. The engine clears the alt stack at the end of each script |
| `isExecuting()` | False inside a branch that does not run |
| `usedSigOps()`, `usedScriptUnits()` | Cost so far |
| `withOpcodeExecutionLogBuffer()` | Turns on the log. Call it before executing |
| `opcodeExecutionLog()` | The log: one line per opcode, with both stacks as they were **before** it. Opcodes in branches that do not run are listed too |
| `free()` | Releases the engine's memory |

`flags` is `{ sigopScriptUnits }`, like `EngineFlags` in Rust. Leave it out to use the network's value.

| Function | Result |
|---|---|
| `disassembleScript(scriptHex)` | The script's opcodes as text (`script_to_str` in Rust). Throws on malformed input |
| `engineVersion()` | Version of the embedded `kaspa-txscript` crate |
| `bindingVersion()` | Version of this package |

### Errors

The class throws an `Error` with a `code`:

- The variant name of Rust's `TxScriptError`, such as `EvalFalse`, `VerifyError`, `UnsatisfiedLockTime` or `ExceededCommittedScriptUnits`.
- `InvalidArgument`: an argument has the wrong type or value, or the JSON is not a valid SDK transaction.
- `EngineConsumed`: the engine was already used up by `executeAndReturnStacks()`.

If the engine itself panics, the call throws a `WebAssembly.RuntimeError` without a `code`. Treat any exception as a failed script.

### Differences from Rust

- The engine owns its data. Signature cache, reused hash values and covenant context are created for you.
- The log buffer belongs to the engine and is read with `opcodeExecutionLog()`.
- There is no `SeqCommitAccessor`, because it needs chain data. As in Rust without one, `OpChainblockSeqCommit` fails with `InvalidOpcode`, although the network may accept the script.

The generated `.d.ts` also lists classes that come from the Kaspa crates, such as `Address` and `NetworkId`. They are not part of this API. Do not mix them with the SDK's classes of the same name: objects cannot be shared between two WASM modules.

## Checking a whole transaction

A successful `execute()` only means that the script of that one input succeeded. To decide whether a transaction is valid, your app also has to:

1. Run **every** input, each with its own engine.
2. Use `fromTransactionInputWithScriptUnitsLimit` with the limit the network applies to that input:
   - Transaction version 0: `sigOpCount * 100000 + 9999`
   - Transaction version 1: `computeBudget * 10000 + 9999`
3. Recompute the transaction ID with the SDK. The `id` in the JSON is ignored here.
4. Check that there is at least one input and one output, that no output is 0, and that outputs do not exceed inputs. Add amounts with `BigInt`.
5. Reject a UTXO that is spent twice, transaction versions above 1, and covenant outputs in version 0.
6. Reject a UTXO whose `scriptPublicKey` version is not 0, unless you expect it. Kaspa accepts such a spend without running the script, so `execute()` succeeds with no signature at all.

Even then, the following is not proven:

| Not checked | Why |
|---|---|
| The UTXO exists, is unspent, and has the given amount and script | Needs a node. The UTXO data is taken from the JSON as it is |
| A time-locked spend is already allowed | The engine compares the script's lock time with the transaction's `lockTime`, not with the current time. A refund can succeed here days before the network accepts it |
| The fee is high enough | Mempool policy |
| `storageMass` is correct | Not a script rule |
| Relative lock times (`sequence`) and coinbase maturity | Need the current DAA score |
| Other transaction rules, such as size and count limits, the maximum coin supply, `gas` and `subnetworkId` | Not script rules |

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

To publish a release, change `version` in `Cargo.toml`, run `cargo test` to update `Cargo.lock`, and push both files to `main`. If that version has no tag yet, CI creates the tag (`v` plus the version) and a GitHub release with a zip of `pkg/` and its SHA-256 checksum. Do not create the tag yourself: CI would then skip the release.

## Updating the engine

A Kaspa hard fork can change script rules, and an outdated engine could then give wrong answers. For each RustyKaspa release:

1. Compare the changes in `crypto/txscript` and `consensus/core`, including the public methods of `TxScriptEngine`.
2. Update the pinned versions in `Cargo.toml` and `engineVersion()` in `src/lib.rs`.
3. Check the steps in [Checking a whole transaction](#checking-a-whole-transaction) against RustyKaspa's `consensus/src/processes/transaction_validator`.
4. Recreate the fixtures with the matching SDK and run all tests. `tests/node/make-fixtures.mjs` creates two of them.

Do not use the Git tag `v2.1.0` of RustyKaspa as a dependency. It pins a yanked crate, so a new project cannot resolve it.

The [specification](kaspa-txscript-engine-wasm.SPEC.md) describes version 0.1.0, which had a `validateTransaction` function instead of the `TxScriptEngine` class.

## License

[ISC](LICENSE). The package embeds code from [RustyKaspa](https://github.com/kaspanet/rusty-kaspa), also under the ISC license, Copyright (c) 2022-2024 Kaspa developers, and from other open-source crates listed in `Cargo.lock`.
