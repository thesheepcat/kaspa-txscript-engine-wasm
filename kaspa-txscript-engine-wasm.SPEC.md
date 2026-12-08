# Technical specification: `kaspa-txscript-engine-wasm`

## 1. Purpose

Build a small WebAssembly package that runs the official Kaspa script engine (`TxScriptEngine`) inside a JavaScript app, with no node and no network. Given a signed transaction and the UTXOs it spends, it answers one question: **would the Kaspa network's script rules accept this spend?**

The official Kaspa WASM SDK can build and sign scripts but does not expose the engine. This package fills that gap. Its first consumer is the "Kaspa Offline Exchange" app, which loads it next to the official SDK.

### In scope

- Validate all inputs of a signed transaction.
- Refuse scripts that contain zero-knowledge or chain-dependent opcodes.
- Disassemble a script for display and debugging.
- Produce `web` and `nodejs` packages with TypeScript types.

### Out of scope

- Building scripts, signing, key handling, networking, storage.
- Changing or forking RustyKaspa. Use its published crates only.

## 2. What a valid result means

`valid: true` means that the transaction ID matches its contents, outputs do not exceed inputs, and every input script succeeds within the compute limit the input commits to.

It does **not** prove any of the following. The README must say so, because the calling app has to cover them:

| Not checked | Why |
|---|---|
| The UTXO exists and is unspent | Needs a node |
| A time-locked spend is already allowed | The engine compares the script's lock time with the transaction's `lockTime`, not with the current time. A refund can be `valid` days before the network accepts it |
| The fee is high enough | Mempool policy |
| `storageMass` is correct | Not a script rule |
| Relative lock times (`sequence`) and coinbase maturity | Need the current DAA score |

## 3. Dependencies

Use exactly these Kaspa versions, and commit `Cargo.lock`:

| Crate | Version | Reason |
|---|---|---|
| `kaspa-txscript` | `=2.2.0` | The engine. See below |
| `kaspa-consensus-core` | `=2.1.0` | Transaction types. Source is identical to the RustyKaspa `v2.1.0` tag |

**Do not use the Git tag `v2.1.0` as a dependency.** It pins `risc0-circuit-recursion =4.0.4`, which has been yanked from crates.io, so a new project cannot resolve it. `kaspa-txscript` 2.1.0 is also yanked. The 2.2.0 source differs from the `v2.1.0` tag only in zero-knowledge code, which this package blocks.

Do not enable the `wasm32-sdk` features of these crates. They are not needed.

### Toolchain

- Rust 1.95 or newer, with the `wasm32-unknown-unknown` target
- `wasm-pack` 0.13.0 or newer
- A C compiler that can target WebAssembly (`clang`), needed by `secp256k1-sys`
- Node.js 22

## 4. Repository layout

```text
Cargo.toml
Cargo.lock                  committed
rustfmt.toml
LICENSE                     ISC
README.md
build.sh
src/lib.rs                  exported functions and TypeScript types
src/model.rs                parsing of the SDK's transaction JSON
src/validate.rs             validation logic, no JavaScript types
tests/validation.rs         native Rust tests
tests/fixtures/*.json       transactions signed by the official SDK (Appendix A)
tests/node/smoke.mjs        test of the built nodejs package
.github/workflows/ci.yml
pkg/                        build output, not committed
```

## 5. JavaScript API

```ts
export default function init(module?: InitInput): Promise<InitOutput>; // web build only
export function validateTransaction(safeJson: string): ValidationReport;
export function disassembleScript(scriptHex: string): string; // throws on malformed input
export function engineVersion(): string;  // "2.2.0"
export function bindingVersion(): string; // this package's version

export interface ValidationReport {
  valid: boolean;               // true only if error is null
  transactionId: string | null; // recomputed from the contents
  feeSompi: string | null;      // inputs minus outputs
  inputs: InputReport[];        // inputs executed so far; stops at the first failure
  error: ValidationError | null;
}
export interface InputReport {
  index: number;
  usedScriptUnits: string;
  allowedScriptUnits: string;
}
export interface ValidationError {
  code: ValidationErrorCode;
  message: string;              // for logs, not for end users
  inputIndex: number | null;
}
```

`safeJson` is the exact output of `Transaction.serializeToSafeJSON()` in the official SDK. It includes the UTXO of each input, and it encodes 64-bit integers as strings. Strings are used in the report for the same reason.

The generated `.d.ts` also lists helpers and classes that come from the Kaspa crates, such as `Address` and `NetworkId`. They are not part of this API. Consumers must not mix them with the SDK's classes of the same name, because objects cannot be shared between two WASM modules.

### Usage

```ts
import initEngine, { validateTransaction } from './txscript-engine/kaspa_txscript_engine.js';

await initEngine();
const report = validateTransaction(tx.serializeToSafeJSON());
if (!report.valid) console.warn(report.error?.code, report.error?.message);
```

### Error codes

| Code | Meaning |
|---|---|
| `INVALID_JSON` | Not JSON, or a field is missing or has the wrong type |
| `INVALID_TRANSACTION` | A number or hex value is invalid, there are no inputs or outputs, amounts overflow, covenant data is inconsistent, or `sigOpCount`/`computeBudget` do not fit the transaction version |
| `TX_ID_MISMATCH` | The `id` field differs from the recomputed ID |
| `SPEND_TOO_HIGH` | Outputs exceed inputs |
| `BLOCKED_OPCODE` | The script contains a blocked opcode |
| `SCRIPT_UNITS_EXCEEDED` | The script costs more than the input commits to |
| `LOCK_TIME` | The script's lock time is not satisfied by the transaction |
| `SCRIPT_FAILED` | Any other script failure: wrong secret, wrong signature, malformed script |

Invalid data is always reported in `error`, never thrown. If the engine itself panics, the call throws a `WebAssembly.RuntimeError`. Consumers must treat any exception as "not valid".

## 6. Validation rules

Apply these in order and stop at the first failure.

1. Parse the JSON and convert it to consensus types.
   - Version 0 inputs use `sigOpCount`, and `computeBudget` must be 0.
   - Version 1 and later use `computeBudget`, and `sigOpCount` must be 0.
2. Recompute the transaction ID and compare it with `id`.
3. Require at least one input and one output. Check that the sums do not overflow and that outputs do not exceed inputs.
4. Build the covenant context with `CovenantsContext::from_tx` and pass it to the engine. Without this, covenant opcodes silently see an empty context.
5. For each input, scan the UTXO script, the signature script and, for P2SH, the redeem script. Reject these opcodes even in a branch that would not run:
   - `OpZkPrecompile` (`0xa6`)
   - `OpChainblockSeqCommit` (`0xd4`), because it needs chain data
6. Execute the input with the same limit as consensus: `input.compute_commit.allowed_script_units()`. Do not use `from_transaction_input`, which applies no limit.

**Scan opcodes, not bytes.** The values `a6` and `d4` can appear inside hashes, keys and secrets, so a byte search would reject valid scripts.

Blocking zero-knowledge opcodes does not make the package smaller. The engine's opcode table always references that code, so it stays in the binary.

## 7. Reference implementation

This code was built, linted with Clippy (warnings as errors) and tested. Use it as the starting point.

### `Cargo.toml`

```toml
[package]
name = "kaspa-txscript-engine-wasm"
version = "0.1.0"
edition = "2024"
rust-version = "1.95"
license = "ISC"
description = "WebAssembly bindings for offline validation with the Kaspa TxScriptEngine"

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
kaspa-consensus-core = "=2.1.0"
kaspa-hashes = "2.1"
kaspa-txscript = "=2.2.0"
kaspa-txscript-errors = "2.1"
hex = "0.4"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
js-sys = "0.3"
wasm-bindgen = "0.2.100"

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
strip = true
overflow-checks = true

[package.metadata.wasm-pack.profile.release]
wasm-opt = ["-Oz", "--enable-bulk-memory", "--enable-nontrapping-float-to-int", "--enable-sign-ext", "--enable-mutable-globals", "--enable-reference-types", "--enable-multivalue"]
```

The `wasm-opt` flags are required. Without them, the `wasm-opt` downloaded by `wasm-pack` 0.13.0 rejects the compiler's output and the build fails.

### `rustfmt.toml`

```toml
max_width = 135
use_field_init_shorthand = true
use_small_heuristics = "Max"
```

### `src/lib.rs`

```rust
//! Offline validation of signed Kaspa transactions with the official `TxScriptEngine`.
pub mod model;
pub mod validate;

use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
export type ValidationErrorCode =
  | "INVALID_JSON"
  | "INVALID_TRANSACTION"
  | "TX_ID_MISMATCH"
  | "SPEND_TOO_HIGH"
  | "BLOCKED_OPCODE"
  | "SCRIPT_UNITS_EXCEEDED"
  | "LOCK_TIME"
  | "SCRIPT_FAILED";
export interface ValidationError {
  code: ValidationErrorCode;
  message: string;
  inputIndex: number | null;
}
export interface InputReport {
  index: number;
  usedScriptUnits: string;
  allowedScriptUnits: string;
}
export interface ValidationReport {
  valid: boolean;
  transactionId: string | null;
  feeSompi: string | null;
  inputs: InputReport[];
  error: ValidationError | null;
}
"#;

/// Executes every input of a signed transaction, given as the output of
/// `Transaction.serializeToSafeJSON()` from the official SDK.
/// Invalid input is reported in `error`; it is never thrown.
#[wasm_bindgen(js_name = validateTransaction, unchecked_return_type = "ValidationReport")]
pub fn validate_transaction(safe_json: &str) -> Result<JsValue, JsValue> {
    let report = validate::validate_transaction(safe_json);
    js_sys::JSON::parse(&serde_json::to_string(&report).expect("report is serializable"))
}

/// Human-readable opcodes of a hex-encoded script. Throws on malformed input.
#[wasm_bindgen(js_name = disassembleScript)]
pub fn disassemble_script(script_hex: &str) -> Result<String, JsError> {
    Ok(kaspa_txscript::script_to_str(&hex::decode(script_hex)?)?)
}

/// Version of the embedded `kaspa-txscript` crate.
#[wasm_bindgen(js_name = engineVersion)]
pub fn engine_version() -> String {
    "2.2.0".into()
}

/// Version of this package.
#[wasm_bindgen(js_name = bindingVersion)]
pub fn binding_version() -> String {
    env!("CARGO_PKG_VERSION").into()
}
```

### `src/model.rs`

```rust
//! Mirror of the JSON produced by `Transaction.serializeToSafeJSON()` in the official SDK (u64 as strings).
use kaspa_consensus_core::{
    mass::{ComputeBudget, SigopCount},
    subnets::SubnetworkId,
    tx::{
        ComputeCommit, CovenantBinding, ScriptPublicKey, Transaction, TransactionId, TransactionInput, TransactionOutpoint,
        TransactionOutput, UtxoEntry,
    },
};
use kaspa_hashes::Hash;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeUtxo {
    pub amount: String,
    pub script_public_key: ScriptPublicKey,
    pub block_daa_score: String,
    pub is_coinbase: bool,
    #[serde(default)]
    pub covenant_id: Option<Hash>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeInput {
    pub transaction_id: TransactionId,
    pub index: u32,
    pub sequence: String,
    pub sig_op_count: u8,
    #[serde(default)]
    pub compute_budget: u16,
    pub signature_script: String,
    pub utxo: SafeUtxo,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeCovenant {
    pub authorizing_input: u16,
    pub covenant_id: Hash,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeOutput {
    pub value: String,
    pub script_public_key: ScriptPublicKey,
    #[serde(default)]
    pub covenant: Option<SafeCovenant>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeTransaction {
    pub id: TransactionId,
    pub version: u16,
    pub inputs: Vec<SafeInput>,
    pub outputs: Vec<SafeOutput>,
    pub subnetwork_id: SubnetworkId,
    pub lock_time: String,
    pub gas: String,
    #[serde(default, alias = "mass")]
    pub storage_mass: String,
    pub payload: String,
}

fn num(v: &str, field: &str) -> Result<u64, String> {
    v.parse().map_err(|_| format!("{field}: not an unsigned 64-bit integer"))
}

impl SafeTransaction {
    pub fn into_parts(self) -> Result<(TransactionId, Transaction, Vec<UtxoEntry>), String> {
        let budget = ComputeCommit::version_expects_compute_budget_field(self.version);
        let (mut inputs, mut utxos) = (vec![], vec![]);
        for i in self.inputs {
            let commit: ComputeCommit = match (budget, i.sig_op_count, i.compute_budget) {
                (true, 0, b) => ComputeBudget(b).into(),
                (false, s, 0) => SigopCount(s).into(),
                _ => return Err(format!("sigOpCount/computeBudget do not match transaction version {}", self.version)),
            };
            inputs.push(TransactionInput::new_with_mass(
                TransactionOutpoint::new(i.transaction_id, i.index),
                hex::decode(&i.signature_script).map_err(|e| format!("signatureScript: {e}"))?,
                num(&i.sequence, "sequence")?,
                commit,
            ));
            utxos.push(UtxoEntry::new(
                num(&i.utxo.amount, "utxo.amount")?,
                i.utxo.script_public_key,
                num(&i.utxo.block_daa_score, "utxo.blockDaaScore")?,
                i.utxo.is_coinbase,
                i.utxo.covenant_id,
            ));
        }
        let outputs = self
            .outputs
            .into_iter()
            .map(|o| {
                Ok(TransactionOutput {
                    value: num(&o.value, "output.value")?,
                    script_public_key: o.script_public_key,
                    covenant: o
                        .covenant
                        .map(|c| CovenantBinding { authorizing_input: c.authorizing_input, covenant_id: c.covenant_id }),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let tx = Transaction::new(
            self.version,
            inputs,
            outputs,
            num(&self.lock_time, "lockTime")?,
            self.subnetwork_id,
            num(&self.gas, "gas")?,
            hex::decode(&self.payload).map_err(|e| format!("payload: {e}"))?,
        );
        if !self.storage_mass.is_empty() {
            tx.set_storage_mass(num(&self.storage_mass, "storageMass")?);
        }
        Ok((self.id, tx, utxos))
    }
}
```

### `src/validate.rs`

```rust
use crate::model::SafeTransaction;
use kaspa_consensus_core::{
    hashing::sighash::SigHashReusedValuesUnsync,
    tx::{PopulatedTransaction, VerifiableTransaction},
};
use kaspa_txscript::{
    EngineCtx, EngineFlags, TxScriptEngine, caches::Cache, covenants::CovenantsContext, opcodes::codes, parse_script,
    script_class::ScriptClass,
};
use kaspa_txscript_errors::TxScriptError;
use serde::Serialize;

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    InvalidJson,
    InvalidTransaction,
    TxIdMismatch,
    SpendTooHigh,
    BlockedOpcode,
    ScriptUnitsExceeded,
    LockTime,
    ScriptFailed,
}
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub code: Code,
    pub message: String,
    pub input_index: Option<usize>,
}
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InputReport {
    pub index: usize,
    pub used_script_units: String,
    pub allowed_script_units: String,
}
#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub valid: bool,
    pub transaction_id: Option<String>,
    pub fee_sompi: Option<String>,
    pub inputs: Vec<InputReport>,
    pub error: Option<Failure>,
}

const BLOCKED: [u8; 2] = [codes::OpZkPrecompile, codes::OpChainblockSeqCommit];
type Reused = SigHashReusedValuesUnsync;

/// Walks real opcodes (never raw bytes) and returns the last push, i.e. the P2SH redeem script.
fn scan(script: &[u8]) -> Result<Option<Vec<u8>>, (Code, String)> {
    let mut last = None;
    for op in parse_script::<PopulatedTransaction, Reused>(script) {
        let op = op.map_err(|e| (Code::ScriptFailed, e.to_string()))?;
        if BLOCKED.contains(&op.value()) {
            return Err((Code::BlockedOpcode, format!("opcode 0x{:02x} is not allowed", op.value())));
        }
        last = op.is_push_opcode().then(|| op.get_data().to_vec());
    }
    Ok(last)
}

fn map(e: TxScriptError) -> (Code, String) {
    let code = match e {
        TxScriptError::ExceededCommittedScriptUnits { .. } => Code::ScriptUnitsExceeded,
        TxScriptError::UnsatisfiedLockTime(_) => Code::LockTime,
        _ => Code::ScriptFailed,
    };
    (code, e.to_string())
}

pub fn validate_transaction(json: &str) -> Report {
    let mut report = Report::default();
    if let Err((code, message, input_index)) = run(json, &mut report) {
        report.error = Some(Failure { code, message, input_index });
    }
    report.valid = report.error.is_none();
    report
}

fn run(json: &str, report: &mut Report) -> Result<(), (Code, String, Option<usize>)> {
    let parsed: SafeTransaction = serde_json::from_str(json).map_err(|e| (Code::InvalidJson, e.to_string(), None))?;
    let (claimed, tx, utxos) = parsed.into_parts().map_err(|m| (Code::InvalidTransaction, m, None))?;
    report.transaction_id = Some(tx.id().to_string());
    if claimed != tx.id() {
        return Err((Code::TxIdMismatch, format!("claimed {claimed}, computed {}", tx.id()), None));
    }
    if tx.inputs.is_empty() || tx.outputs.is_empty() {
        return Err((Code::InvalidTransaction, "transaction needs at least one input and one output".into(), None));
    }
    let total = |mut it: Box<dyn Iterator<Item = u64> + '_>| it.try_fold(0u64, |a, v| a.checked_add(v));
    let overflow = || (Code::InvalidTransaction, "amount overflow".to_string(), None);
    let total_in = total(Box::new(utxos.iter().map(|u| u.amount))).ok_or_else(overflow)?;
    let total_out = total(Box::new(tx.outputs.iter().map(|o| o.value))).ok_or_else(overflow)?;
    let fee = total_in.checked_sub(total_out).ok_or((Code::SpendTooHigh, format!("outputs {total_out} > inputs {total_in}"), None))?;
    report.fee_sompi = Some(fee.to_string());

    let populated = PopulatedTransaction::new(&tx, utxos);
    let covenants = CovenantsContext::from_tx(&populated).map_err(|e| (Code::InvalidTransaction, e.to_string(), None))?;
    let cache = Cache::new(64);
    let reused = Reused::new();
    let ctx = EngineCtx::new(&cache).with_reused(&reused).with_covenants_ctx(&covenants);
    for (i, (input, entry)) in populated.populated_inputs().enumerate() {
        let at = |(c, m): (Code, String)| (c, m, Some(i));
        scan(entry.script_public_key.script()).map_err(at)?;
        let last = scan(&input.signature_script).map_err(at)?;
        if ScriptClass::from_script(&entry.script_public_key) == ScriptClass::ScriptHash {
            scan(&last.unwrap_or_default()).map_err(at)?;
        }
        // Same limit as consensus `check_scripts`.
        let limit = input.compute_commit.allowed_script_units();
        let mut vm = TxScriptEngine::from_transaction_input_with_script_units_limit(
            &populated,
            input,
            i,
            entry,
            ctx,
            EngineFlags::default(),
            limit,
        );
        let result = vm.execute();
        report.inputs.push(InputReport {
            index: i,
            used_script_units: vm.used_script_units().0.to_string(),
            allowed_script_units: limit.0.to_string(),
        });
        result.map_err(|e| at(map(e)))?;
    }
    Ok(())
}
```

### `tests/validation.rs`

```rust
use kaspa_txscript_engine_wasm::validate::{Code, Report, validate_transaction};

const REDEEM: &str = include_str!("fixtures/redeem_valid.json");

fn code(r: &Report) -> Option<Code> {
    r.error.as_ref().map(|e| e.code)
}

/// Applies a change to the valid fixture, then validates it.
fn mutate(f: impl FnOnce(&mut serde_json::Value)) -> Report {
    let mut v = serde_json::from_str(REDEEM).unwrap();
    f(&mut v);
    validate_transaction(&v.to_string())
}

#[test]
fn accepts_valid_spends() {
    let r = validate_transaction(REDEEM);
    assert!(r.valid, "{r:?}");
    assert_eq!(r.fee_sompi.as_deref(), Some("368800"));
    assert_eq!((r.inputs[0].used_script_units.as_str(), r.inputs[0].allowed_script_units.as_str()), ("100335", "109999"));
    assert!(validate_transaction(include_str!("fixtures/refund_valid.json")).valid);
}

#[test]
fn rejects_invalid_scripts() {
    assert_eq!(code(&validate_transaction(include_str!("fixtures/redeem_wrong_secret.json"))), Some(Code::ScriptFailed));
    assert_eq!(code(&validate_transaction(include_str!("fixtures/refund_early.json"))), Some(Code::LockTime));
    assert_eq!(code(&validate_transaction(include_str!("fixtures/zk_blocked.json"))), Some(Code::BlockedOpcode));
}

#[test]
fn rejects_tampering() {
    assert_eq!(code(&mutate(|v| v["outputs"][0]["value"] = "1".into())), Some(Code::TxIdMismatch));
    assert_eq!(code(&mutate(|v| v["inputs"][0]["utxo"]["amount"] = "20000000000".into())), Some(Code::ScriptFailed));
    assert_eq!(code(&mutate(|v| v["inputs"][0]["utxo"]["amount"] = "5".into())), Some(Code::SpendTooHigh));
    assert_eq!(code(&mutate(|v| v["inputs"][0]["sigOpCount"] = 0.into())), Some(Code::ScriptUnitsExceeded));
}

#[test]
fn rejects_malformed_input() {
    assert_eq!(code(&validate_transaction("{")), Some(Code::InvalidJson));
    assert_eq!(code(&mutate(|v| v["lockTime"] = "-1".into())), Some(Code::InvalidTransaction));
    assert_eq!(code(&mutate(|v| v["inputs"][0]["computeBudget"] = 1.into())), Some(Code::InvalidTransaction));
}
```

## 8. Build

`build.sh`:

```bash
#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
for target in web nodejs; do
  wasm-pack build --release --target "$target" --out-name kaspa_txscript_engine --out-dir "pkg/$target" -- --locked
done
```

Reference size of the `web` build: 2.07 MB, or 1.47 MB with gzip.

To use the package, copy these files from `pkg/web` into the app:

- `kaspa_txscript_engine.js`
- `kaspa_txscript_engine.d.ts`
- `kaspa_txscript_engine_bg.wasm`
- `kaspa_txscript_engine_bg.wasm.d.ts`

In a page with a Content Security Policy, `script-src` must include `'wasm-unsafe-eval'`.

## 9. Tests

The native tests in section 7 must pass. Add these:

| Test | Expected result |
|---|---|
| `disassembleScript` on the redeem script of `redeem_valid.json` | Contains `OpSHA256` and `OpCheckLockTimeVerify` |
| `disassembleScript("zz")` | Throws |
| A contract whose secret contains the bytes `a6` and `d4`, signed with the official SDK | `valid: true` |
| A version 1 transaction with `computeBudget: 10`, signed with the official SDK | `valid: true` |
| Node smoke test: every fixture through `pkg/nodejs` | Same results as the native tests |

Use the official SDK v2.1.0 to create new fixtures: <https://github.com/kaspanet/rusty-kaspa/releases/tag/v2.1.0>. Use throwaway keys only.

## 10. Continuous integration and releases

On every push and pull request:

1. `cargo fmt --check`
2. `cargo clippy --locked --all-targets -- -D warnings`
3. `cargo test --locked`
4. `./build.sh`
5. `node tests/node/smoke.mjs`

On a `v*` tag, also attach a zip of `pkg/` and its SHA-256 checksum to a GitHub release.

### Updating the engine

A Kaspa hard fork can change script rules, and an outdated engine could then give wrong answers. For each RustyKaspa release:

1. Compare the changes in `crypto/txscript` and `consensus/core`.
2. Update the pinned versions and `engineVersion()`.
3. Check the limit logic against `check_scripts` in RustyKaspa's `consensus/src/processes/transaction_validator/tx_validation_in_utxo_context.rs`.
4. Recreate the fixtures with the matching SDK and run all tests.

## 11. Acceptance criteria

- A fresh clone builds with `./build.sh` and no changes to RustyKaspa.
- All tests and CI steps pass.
- The `web` package loads in the same page as the official SDK v2.1.0 and validates its `serializeToSafeJSON()` output without conversion.
- The package makes no network requests.
- The README covers usage, error codes and the limits in section 2.

## Appendix A: test fixtures

Signed with the official SDK v2.1.0 for `testnet-10`, using public test keys and a made-up UTXO. Save each one under `tests/fixtures/`.

### `redeem_valid.json`

```json
{"id":"3f8658d90efc5dc426ad0c09e847926da9a292face0ff6d881eaeb51d8713a47","version":0,"inputs":[{"transactionId":"1111111111111111111111111111111111111111111111111111111111111111","index":0,"sequence":"0","sigOpCount":1,"computeBudget":0,"signatureScript":"41169081439a000f46eb466124e8b64922257e3da0543bc78665e8ba6023dab46b5055df43bef7418a3e63363ce12fcb5305de1a8f3637f251cd881ff2b225aaa101204242424242424242424242424242424242424242424242424242424242424242514c766382012088a820425ed4e4a36b30ea21b90e21c712c649e8214c29b7eaf68089d1039c6e55384c8820c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5ac670600505c18a301b02079be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798ac68","utxo":{"address":"kaspatest:pzrdkz0lrxe70yqmeh6mrqpec86tk7q0t6ccy7pld589p2h5hqu4u4q6xzn79","amount":"10000000000","scriptPublicKey":"0000aa2086db09ff19b3e7901bcdf5b18039c1f4bb780f5eb182783f6d0e50aaf4b8395e87","blockDaaScore":"1000","isCoinbase":false,"covenantId":null}}],"outputs":[{"value":"9999631200","scriptPublicKey":"000020f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9ac","covenant":null}],"subnetworkId":"0000000000000000000000000000000000000000","lockTime":"0","gas":"0","storageMass":"0","payload":""}
```

### `redeem_wrong_secret.json`

```json
{"id":"3f8658d90efc5dc426ad0c09e847926da9a292face0ff6d881eaeb51d8713a47","version":0,"inputs":[{"transactionId":"1111111111111111111111111111111111111111111111111111111111111111","index":0,"sequence":"0","sigOpCount":1,"computeBudget":0,"signatureScript":"41e5e70eeb1c806590f198ba343200bd5377e44a4db1517d08f4b8b614529fcbca42e881f73dce8c2b80ebb49ca1fe5122937d13fb0a1ffbbf9227c2abea428af001204343434343434343434343434343434343434343434343434343434343434343514c766382012088a820425ed4e4a36b30ea21b90e21c712c649e8214c29b7eaf68089d1039c6e55384c8820c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5ac670600505c18a301b02079be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798ac68","utxo":{"address":"kaspatest:pzrdkz0lrxe70yqmeh6mrqpec86tk7q0t6ccy7pld589p2h5hqu4u4q6xzn79","amount":"10000000000","scriptPublicKey":"0000aa2086db09ff19b3e7901bcdf5b18039c1f4bb780f5eb182783f6d0e50aaf4b8395e87","blockDaaScore":"1000","isCoinbase":false,"covenantId":null}}],"outputs":[{"value":"9999631200","scriptPublicKey":"000020f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9ac","covenant":null}],"subnetworkId":"0000000000000000000000000000000000000000","lockTime":"0","gas":"0","storageMass":"0","payload":""}
```

### `refund_valid.json`

```json
{"id":"efb16f86a86d28c5ab140ba0c03174b6f2a4e06f6a6a9734842cc9efe732343a","version":0,"inputs":[{"transactionId":"1111111111111111111111111111111111111111111111111111111111111111","index":0,"sequence":"0","sigOpCount":1,"computeBudget":0,"signatureScript":"41fb9229b268ea626566418d10ecf04152d4f49c26a4fc57d9db79321c43e12d1677f0c7756277a944d5b331ef21cd03ffb2167d599305aa128d79d69b461e5e0201004c766382012088a820425ed4e4a36b30ea21b90e21c712c649e8214c29b7eaf68089d1039c6e55384c8820c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5ac670600505c18a301b02079be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798ac68","utxo":{"address":"kaspatest:pzrdkz0lrxe70yqmeh6mrqpec86tk7q0t6ccy7pld589p2h5hqu4u4q6xzn79","amount":"10000000000","scriptPublicKey":"0000aa2086db09ff19b3e7901bcdf5b18039c1f4bb780f5eb182783f6d0e50aaf4b8395e87","blockDaaScore":"1000","isCoinbase":false,"covenantId":null}}],"outputs":[{"value":"9999631200","scriptPublicKey":"000020f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9ac","covenant":null}],"subnetworkId":"0000000000000000000000000000000000000000","lockTime":"1800000000000","gas":"0","storageMass":"0","payload":""}
```

### `refund_early.json`

```json
{"id":"6ac8cb882ac9bf4b9530ba9520785c9cfbfb9caf5f3367aad67c0c83f3c5aca2","version":0,"inputs":[{"transactionId":"1111111111111111111111111111111111111111111111111111111111111111","index":0,"sequence":"0","sigOpCount":1,"computeBudget":0,"signatureScript":"418b6e6cecf3f3ce6c23edc3509c06b6fa7e22188a96a70465f7a15cfe7bd63ac63afa2807f6d9680ec2606d041d0912b4f269a8d2e8d119f03e2a8687ca2eb27301004c766382012088a820425ed4e4a36b30ea21b90e21c712c649e8214c29b7eaf68089d1039c6e55384c8820c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5ac670600505c18a301b02079be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798ac68","utxo":{"address":"kaspatest:pzrdkz0lrxe70yqmeh6mrqpec86tk7q0t6ccy7pld589p2h5hqu4u4q6xzn79","amount":"10000000000","scriptPublicKey":"0000aa2086db09ff19b3e7901bcdf5b18039c1f4bb780f5eb182783f6d0e50aaf4b8395e87","blockDaaScore":"1000","isCoinbase":false,"covenantId":null}}],"outputs":[{"value":"9999631200","scriptPublicKey":"000020f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9ac","covenant":null}],"subnetworkId":"0000000000000000000000000000000000000000","lockTime":"1799999999999","gas":"0","storageMass":"0","payload":""}
```

### `zk_blocked.json`

```json
{"id":"3f8658d90efc5dc426ad0c09e847926da9a292face0ff6d881eaeb51d8713a47","version":0,"inputs":[{"transactionId":"1111111111111111111111111111111111111111111111111111111111111111","index":0,"sequence":"0","sigOpCount":1,"computeBudget":0,"signatureScript":"5101a6","utxo":{"address":"kaspatest:pzvl9cdutd98etksslxe4jmg043mjj490tyn9aq5zyxdazx9wy522h8u89ez5","amount":"10000000000","scriptPublicKey":"0000aa2099f2e1bc5b4a7caed087cd9acb687d63b94aa57ac932f414110cde88c57128a587","blockDaaScore":"1000","isCoinbase":false,"covenantId":null}}],"outputs":[{"value":"9999631200","scriptPublicKey":"000020f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9ac","covenant":null}],"subnetworkId":"0000000000000000000000000000000000000000","lockTime":"0","gas":"0","storageMass":"0","payload":""}
```
