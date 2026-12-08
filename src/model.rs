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
use serde::{Deserialize, Deserializer, de::Error};

/// Accepts only the hex string that the SDK emits. The crate's own `Deserialize` is unsafe on untrusted JSON:
/// on wasm32 it dereferences a number as a raw pointer, and it panics on some malformed objects.
fn spk_from_hex<'de, D: Deserializer<'de>>(d: D) -> Result<ScriptPublicKey, D::Error> {
    String::deserialize(d)?.parse().map_err(D::Error::custom)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeUtxo {
    pub amount: String,
    #[serde(deserialize_with = "spk_from_hex")]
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
    #[serde(deserialize_with = "spk_from_hex")]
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
