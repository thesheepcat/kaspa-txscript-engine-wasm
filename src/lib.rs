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
