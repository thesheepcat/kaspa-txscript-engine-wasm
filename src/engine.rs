//! `TxScriptEngine` as a value that owns its data. No JavaScript types.
//! The Rust engine borrows everything it works on; here one value owns the engine together with that data.
use crate::model::SafeTransaction;
use kaspa_consensus_core::{
    hashing::sighash::SigHashReusedValuesUnsync,
    mass::ScriptUnits,
    tx::{Transaction, TransactionInput, UtxoEntry, VerifiableTransaction},
};
use kaspa_txscript::{EngineCtx, EngineFlags, SigCacheKey, TxScriptEngine, caches::Cache, covenants::CovenantsContext, parse_script};
use kaspa_txscript_errors::TxScriptError;
use self_cell::{MutBorrow, self_cell};
use std::{cell::RefCell, io::Write, rc::Rc};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Raised by the engine itself.
    Script(TxScriptError),
    /// An argument could not be converted to what the engine expects.
    InvalidArgument(String),
    /// `execute_and_return_stacks` was already called. In Rust, the compiler prevents this.
    EngineConsumed,
}

impl Error {
    /// The variant name of `TxScriptError`, such as `EvalFalse`, or `InvalidArgument` or `EngineConsumed`.
    pub fn code(&self) -> String {
        match self {
            Self::Script(e) => format!("{e:?}").chars().take_while(char::is_ascii_alphanumeric).collect(),
            Self::InvalidArgument(_) => "InvalidArgument".into(),
            Self::EngineConsumed => "EngineConsumed".into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Script(e) => e.fmt(f),
            Self::InvalidArgument(message) => f.write_str(message),
            Self::EngineConsumed => f.write_str("the engine was consumed by executeAndReturnStacks"),
        }
    }
}

impl From<TxScriptError> for Error {
    fn from(e: TxScriptError) -> Self {
        Self::Script(e)
    }
}

fn argument(message: impl ToString) -> Error {
    Error::InvalidArgument(message.to_string())
}

/// Stack entries as hex, bottom first.
#[derive(serde::Serialize, Debug, PartialEq, Eq)]
pub struct Stacks {
    pub dstack: Vec<String>,
    pub astack: Vec<String>,
}
impl Stacks {
    fn new<T: AsRef<[u8]>>(dstack: &[T], astack: &[T]) -> Self {
        Self { dstack: dstack.iter().map(hex::encode).collect(), astack: astack.iter().map(hex::encode).collect() }
    }
}

/// Like `PopulatedTransaction`, but owns the transaction.
struct OwnedTransaction {
    tx: Transaction,
    utxos: Vec<UtxoEntry>,
}
impl VerifiableTransaction for OwnedTransaction {
    fn tx(&self) -> &Transaction {
        &self.tx
    }
    fn populated_input(&self, index: usize) -> (&TransactionInput, &UtxoEntry) {
        (&self.tx.inputs[index], &self.utxos[index])
    }
    fn utxo(&self, index: usize) -> Option<&UtxoEntry> {
        self.utxos.get(index)
    }
}

#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<u8>>>);
impl Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

enum Source {
    Empty,
    Script(Vec<u8>),
    Input { tx: Box<OwnedTransaction>, index: usize, covenants: CovenantsContext },
}

type Reused = SigHashReusedValuesUnsync;
struct Owner {
    source: Source,
    cache: Cache<SigCacheKey, bool>,
    reused: Reused,
    log_writer: MutBorrow<Log>,
}
/// `None` once the engine was consumed.
struct Vm<'a>(Option<TxScriptEngine<'a, OwnedTransaction, Reused>>);

self_cell!(
    struct Cell {
        owner: Owner,
        #[not_covariant]
        dependent: Vm,
    }
);

pub struct Engine {
    cell: Cell,
    log: Log,
    logging: bool,
}

impl Engine {
    /// An engine without a script, for use with `execute_opcode`.
    pub fn new(flags: EngineFlags) -> Self {
        Self::build(Source::Empty, flags, None)
    }

    /// Runs a script on its own, without a transaction. Without a limit, cost is not restricted at all.
    pub fn from_script(script: Vec<u8>, flags: EngineFlags, limit: Option<ScriptUnits>) -> Self {
        Self::build(Source::Script(script), flags, limit)
    }

    /// Runs one input of a transaction. Without a limit, cost is not restricted at all, unlike in consensus.
    pub fn from_transaction_input(
        safe_json: &str,
        index: usize,
        flags: EngineFlags,
        limit: Option<ScriptUnits>,
    ) -> Result<Self, Error> {
        let parsed: SafeTransaction = serde_json::from_str(safe_json).map_err(argument)?;
        let (tx, utxos) = parsed.into_parts().map_err(argument)?;
        if index >= tx.inputs.len() {
            return Err(argument(format!("input {index} does not exist, the transaction has {}", tx.inputs.len())));
        }
        let tx = Box::new(OwnedTransaction { tx, utxos });
        // Without this, covenant opcodes silently see an empty context.
        let covenants = CovenantsContext::from_tx(tx.as_ref()).map_err(TxScriptError::from)?;
        Ok(Self::build(Source::Input { tx, index, covenants }, flags, limit))
    }

    fn build(source: Source, flags: EngineFlags, limit: Option<ScriptUnits>) -> Self {
        let log = Log::default();
        let owner = Owner { source, cache: Cache::new(64), reused: Reused::new(), log_writer: MutBorrow::new(log.clone()) };
        let cell = Cell::new(owner, |o| {
            let ctx = EngineCtx::new(&o.cache).with_reused(&o.reused);
            Vm(Some(match (&o.source, limit) {
                (Source::Empty, _) => TxScriptEngine::new(ctx, flags),
                (Source::Script(s), None) => TxScriptEngine::from_script(s, &o.reused, &o.cache, flags),
                (Source::Script(s), Some(limit)) => {
                    TxScriptEngine::from_script_with_script_units_limit(s, &o.reused, &o.cache, limit, flags)
                }
                (Source::Input { tx, index, covenants }, limit) => {
                    let (tx, ctx) = (tx.as_ref(), ctx.with_covenants_ctx(covenants));
                    let (input, utxo) = tx.populated_input(*index);
                    match limit {
                        None => TxScriptEngine::from_transaction_input(tx, input, *index, utxo, ctx, flags),
                        Some(limit) => {
                            TxScriptEngine::from_transaction_input_with_script_units_limit(tx, input, *index, utxo, ctx, flags, limit)
                        }
                    }
                }
            }))
        });
        Self { cell, log, logging: false }
    }

    fn read<R>(&self, f: impl FnOnce(&TxScriptEngine<'_, OwnedTransaction, Reused>) -> R) -> Result<R, Error> {
        self.cell.with_dependent(|_, vm| vm.0.as_ref().map(f)).ok_or(Error::EngineConsumed)
    }

    /// Starts logging each opcode, with both stacks as they are before it. Calling it again has no effect.
    pub fn with_opcode_execution_log_buffer(&mut self) -> Result<(), Error> {
        self.read(|_| ())?;
        if !self.logging {
            self.logging = true;
            self.cell.with_dependent_mut(|o, vm| {
                vm.0 = vm.0.take().map(|engine| engine.with_opcode_execution_log_buffer(o.log_writer.borrow_mut()));
            });
        }
        Ok(())
    }

    /// The log so far. Stays available after the engine was consumed.
    pub fn opcode_execution_log(&self) -> String {
        String::from_utf8_lossy(&self.log.0.borrow()).into_owned()
    }

    pub fn used_sig_ops(&self) -> Result<u16, Error> {
        self.read(|vm| vm.used_sig_ops())
    }

    pub fn used_script_units(&self) -> Result<u64, Error> {
        self.read(|vm| vm.used_script_units().0)
    }

    pub fn is_executing(&self) -> Result<bool, Error> {
        self.read(|vm| vm.is_executing())
    }

    pub fn stacks(&self) -> Result<Stacks, Error> {
        self.read(|vm| Stacks::new(vm.stacks().dstack, vm.stacks().astack))
    }

    /// Executes one opcode, given as its bytes together with the data it pushes.
    pub fn execute_opcode(&mut self, opcode: &[u8]) -> Result<(), Error> {
        self.cell.with_dependent_mut(|_, vm| {
            let vm = vm.0.as_mut().ok_or(Error::EngineConsumed)?;
            let mut opcodes = parse_script(opcode);
            let (Some(opcode), None) = (opcodes.next(), opcodes.next()) else {
                return Err(argument("expected exactly one opcode"));
            };
            Ok(vm.execute_opcode(opcode?)?)
        })
    }

    /// Runs the whole script and checks that it succeeded.
    pub fn execute(&mut self) -> Result<(), Error> {
        self.cell.with_dependent_mut(|_, vm| Ok(vm.0.as_mut().ok_or(Error::EngineConsumed)?.execute()?))
    }

    /// Runs the whole script and returns what it leaves behind, without checking that the result is true.
    /// Consumes the Rust engine.
    pub fn execute_and_return_stacks(&mut self) -> Result<Stacks, Error> {
        self.cell.with_dependent_mut(|_, vm| {
            let stacks = vm.0.take().ok_or(Error::EngineConsumed)?.execute_and_return_stacks()?;
            Ok(Stacks::new(&stacks.dstack, &stacks.astack))
        })
    }
}
