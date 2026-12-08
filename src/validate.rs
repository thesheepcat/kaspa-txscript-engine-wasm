use crate::model::SafeTransaction;
use kaspa_consensus_core::{
    constants::TX_VERSION_TOCCATA,
    hashing::sighash::SigHashReusedValuesUnsync,
    tx::{PopulatedTransaction, Transaction, VerifiableTransaction},
};
use kaspa_txscript::{
    EngineCtx, EngineFlags, TxScriptEngine, caches::Cache, covenants::CovenantsContext, opcodes::codes, parse_script,
    script_class::ScriptClass,
};
use kaspa_txscript_errors::TxScriptError;
use serde::Serialize;
use std::collections::HashSet;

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

/// Context-free consensus rules that the script engine does not cover.
/// Same conditions as `tx_validation_in_isolation.rs` in RustyKaspa.
fn check_consensus_form(tx: &Transaction) -> Result<(), String> {
    if tx.version > TX_VERSION_TOCCATA {
        return Err(format!("unknown transaction version {}", tx.version));
    }
    let mut seen = HashSet::new();
    if let Some(i) = tx.inputs.iter().position(|i| !seen.insert(i.previous_outpoint)) {
        return Err(format!("input {i} spends the same UTXO as an earlier input"));
    }
    if let Some(i) = tx.outputs.iter().position(|o| o.value == 0) {
        return Err(format!("output {i} has a value of 0"));
    }
    if tx.version == 0 && tx.outputs.iter().any(|o| o.covenant.is_some()) {
        return Err("version 0 transactions cannot have covenant outputs".into());
    }
    Ok(())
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
    check_consensus_form(&tx).map_err(|m| (Code::InvalidTransaction, m, None))?;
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
