//! WebAssembly bindings for the official Kaspa `TxScriptEngine`.
//! Conventions follow the `ScriptBuilder` binding in RustyKaspa: bytes as hex or `Uint8Array`, u64 as `bigint`.
pub mod engine;
pub mod model;

use js_sys::{BigInt, Error, JSON, Reflect, Uint8Array};
use kaspa_consensus_core::mass::ScriptUnits;
use kaspa_txscript::EngineFlags;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
/** Mirrors the Rust `EngineFlags`. */
export interface EngineFlags {
  /** Script units charged for each signature operation. Defaults to the native engine default. */
  sigopScriptUnits?: bigint | number;
}
/** Stack entries as hex, bottom first. */
export interface ExecutionStacks {
  dstack: string[];
  astack: string[];
}
/** What the methods of `TxScriptEngine` throw. */
export interface TxScriptEngineError extends Error {
  /** Variant name of the Rust `TxScriptError`, such as "EvalFalse", or "InvalidArgument" or "EngineConsumed". */
  code: string;
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "EngineFlags")]
    pub type EngineFlagsT;
}

type JsResult<T> = Result<T, JsValue>;

fn throw(e: engine::Error) -> JsValue {
    let error = Error::new(&e.to_string());
    let _ = Reflect::set(&error, &"code".into(), &e.code().into());
    error.into()
}

fn invalid(message: &str) -> JsValue {
    throw(engine::Error::InvalidArgument(message.into()))
}

fn bytes(value: &JsValue, name: &str) -> JsResult<Vec<u8>> {
    if let Some(hex) = value.as_string() {
        return hex::decode(hex).map_err(|e| invalid(&format!("{name}: {e}")));
    }
    value.dyn_ref::<Uint8Array>().map(Uint8Array::to_vec).ok_or_else(|| invalid(&format!("{name}: expected hex or Uint8Array")))
}

fn script_units(value: &JsValue, name: &str) -> JsResult<ScriptUnits> {
    let number = value.as_f64().filter(|n| n.fract() == 0.0 && (0.0..=js_sys::Number::MAX_SAFE_INTEGER).contains(n));
    number
        .map(|n| n as u64)
        .or_else(|| value.dyn_ref::<BigInt>().and_then(|n| u64::try_from(n.clone()).ok()))
        .map(ScriptUnits)
        .ok_or_else(|| invalid(&format!("{name}: expected an unsigned 64-bit integer")))
}

fn engine_flags(value: Option<EngineFlagsT>) -> JsResult<EngineFlags> {
    let mut flags = EngineFlags::default();
    if let Some(value) = value {
        let units = Reflect::get(&value, &"sigopScriptUnits".into()).map_err(|_| invalid("flags: expected an object"))?;
        if !units.is_undefined() {
            flags.sigop_script_units = script_units(&units, "flags.sigopScriptUnits")?;
        }
    }
    Ok(flags)
}

fn stacks_to_js(stacks: engine::Stacks) -> JsResult<JsValue> {
    JSON::parse(&serde_json::to_string(&stacks).expect("stacks are serializable"))
}

/// The Kaspa script engine. Each method calls the Rust method of the same name.
/// Failures are thrown as a `TxScriptEngineError`.
#[wasm_bindgen]
pub struct TxScriptEngine(engine::Engine);

#[wasm_bindgen]
impl TxScriptEngine {
    /// An engine without a script or transaction, for use with `executeOpcode`.
    #[wasm_bindgen(constructor)]
    pub fn new(flags: Option<EngineFlagsT>) -> JsResult<TxScriptEngine> {
        Ok(Self(engine::Engine::new(engine_flags(flags)?)))
    }

    /// Runs one input of a transaction, given as the output of `serializeToSafeJSON()`, with no script units limit.
    /// The network does apply a limit, so success here does not mean that the network accepts the input.
    #[wasm_bindgen(js_name = fromTransactionInput)]
    pub fn from_transaction_input(
        #[wasm_bindgen(js_name = safeJson)] safe_json: &str,
        #[wasm_bindgen(js_name = inputIndex)] input_index: u32,
        flags: Option<EngineFlagsT>,
    ) -> JsResult<TxScriptEngine> {
        let flags = engine_flags(flags)?;
        engine::Engine::from_transaction_input(safe_json, input_index as usize, flags, None).map(Self).map_err(throw)
    }

    /// Like `fromTransactionInput`, with a script units limit.
    #[wasm_bindgen(js_name = fromTransactionInputWithScriptUnitsLimit)]
    pub fn from_transaction_input_with_script_units_limit(
        #[wasm_bindgen(js_name = safeJson)] safe_json: &str,
        #[wasm_bindgen(js_name = inputIndex)] input_index: u32,
        #[wasm_bindgen(js_name = scriptUnitsLimit, unchecked_param_type = "bigint | number")] limit: JsValue,
        flags: Option<EngineFlagsT>,
    ) -> JsResult<TxScriptEngine> {
        let (flags, limit) = (engine_flags(flags)?, script_units(&limit, "scriptUnitsLimit")?);
        engine::Engine::from_transaction_input(safe_json, input_index as usize, flags, Some(limit)).map(Self).map_err(throw)
    }

    /// Runs a script without a transaction and without a script units limit. Opcodes that need a transaction fail.
    #[wasm_bindgen(js_name = fromScript)]
    pub fn from_script(
        #[wasm_bindgen(unchecked_param_type = "string | Uint8Array")] script: JsValue,
        flags: Option<EngineFlagsT>,
    ) -> JsResult<TxScriptEngine> {
        Ok(Self(engine::Engine::from_script(bytes(&script, "script")?, engine_flags(flags)?, None)))
    }

    /// Like `fromScript`, with a script units limit.
    #[wasm_bindgen(js_name = fromScriptWithScriptUnitsLimit)]
    pub fn from_script_with_script_units_limit(
        #[wasm_bindgen(unchecked_param_type = "string | Uint8Array")] script: JsValue,
        #[wasm_bindgen(js_name = scriptUnitsLimit, unchecked_param_type = "bigint | number")] limit: JsValue,
        flags: Option<EngineFlagsT>,
    ) -> JsResult<TxScriptEngine> {
        let (flags, limit) = (engine_flags(flags)?, script_units(&limit, "scriptUnitsLimit")?);
        Ok(Self(engine::Engine::from_script(bytes(&script, "script")?, flags, Some(limit))))
    }

    /// Starts logging. Call it before executing, then read `opcodeExecutionLog()`.
    #[wasm_bindgen(js_name = withOpcodeExecutionLogBuffer)]
    pub fn with_opcode_execution_log_buffer(&mut self) -> JsResult<()> {
        self.0.with_opcode_execution_log_buffer().map_err(throw)
    }

    /// Contents of the log buffer: one line per opcode, with both stacks as they were before it.
    /// Includes opcodes in branches that do not run.
    #[wasm_bindgen(js_name = opcodeExecutionLog)]
    pub fn opcode_execution_log(&self) -> String {
        self.0.opcode_execution_log()
    }

    /// Number of signature operations so far.
    #[wasm_bindgen(js_name = usedSigOps)]
    pub fn used_sig_ops(&self) -> JsResult<u16> {
        self.0.used_sig_ops().map_err(throw)
    }

    /// Script units used so far.
    #[wasm_bindgen(js_name = usedScriptUnits)]
    pub fn used_script_units(&self) -> JsResult<u64> {
        self.0.used_script_units().map_err(throw)
    }

    /// False inside a branch that does not run.
    #[wasm_bindgen(js_name = isExecuting)]
    pub fn is_executing(&self) -> JsResult<bool> {
        self.0.is_executing().map_err(throw)
    }

    /// The current stacks. A successful `execute()` removes the final result, so the data stack is then empty.
    #[wasm_bindgen(unchecked_return_type = "ExecutionStacks")]
    pub fn stacks(&self) -> JsResult<JsValue> {
        stacks_to_js(self.0.stacks().map_err(throw)?)
    }

    /// Executes one opcode, together with the data it pushes: "51", or "02abcd".
    #[wasm_bindgen(js_name = executeOpcode)]
    pub fn execute_opcode(&mut self, #[wasm_bindgen(unchecked_param_type = "string | Uint8Array")] opcode: JsValue) -> JsResult<()> {
        self.0.execute_opcode(&bytes(&opcode, "opcode")?).map_err(throw)
    }

    /// Runs the whole script. Throws if it fails.
    pub fn execute(&mut self) -> JsResult<()> {
        self.0.execute().map_err(throw)
    }

    /// Runs the whole script and returns the final stacks. Does not check that the result is true, so returning
    /// normally does not mean that the script succeeded. Afterwards only `opcodeExecutionLog()` still works.
    #[wasm_bindgen(js_name = executeAndReturnStacks, unchecked_return_type = "ExecutionStacks")]
    pub fn execute_and_return_stacks(&mut self) -> JsResult<JsValue> {
        stacks_to_js(self.0.execute_and_return_stacks().map_err(throw)?)
    }
}

/// Human-readable opcodes of a hex-encoded script (`script_to_str` in Rust). Throws on malformed input.
#[wasm_bindgen(js_name = disassembleScript)]
pub fn disassemble_script(#[wasm_bindgen(js_name = scriptHex)] script_hex: &str) -> Result<String, JsError> {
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
