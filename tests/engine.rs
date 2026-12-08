use kaspa_consensus_core::mass::ScriptUnits;
use kaspa_txscript::{EngineFlags, zk_precompiles::tests::helpers};
use kaspa_txscript_engine_wasm::engine::{Engine, Error, Stacks};
use serde_json::{Value, json};

const REDEEM: &str = include_str!("fixtures/redeem_valid.json");
/// What consensus allows for `sigOpCount: 1` (version 0) and for `computeBudget: 10` (version 1).
const NETWORK_LIMIT: u64 = 109_999;

fn code<T>(r: Result<T, Error>) -> String {
    r.err().map(|e| e.code()).unwrap_or_default()
}
fn input(json: &str, limit: Option<u64>) -> Result<Engine, Error> {
    Engine::from_transaction_input(json, 0, EngineFlags::default(), limit.map(ScriptUnits))
}
fn script(script_hex: &str, limit: Option<u64>) -> Engine {
    Engine::from_script(hex::decode(script_hex).unwrap(), EngineFlags::default(), limit.map(ScriptUnits))
}
fn step(engine: &mut Engine, opcode_hex: &str) -> Result<(), Error> {
    engine.execute_opcode(&hex::decode(opcode_hex).unwrap())
}
fn stacks(dstack: &[&str], astack: &[&str]) -> Stacks {
    let own = |s: &[&str]| s.iter().map(|e| e.to_string()).collect();
    Stacks { dstack: own(dstack), astack: own(astack) }
}
/// Applies a change to the valid fixture, then runs it.
fn mutate(f: impl FnOnce(&mut Value)) -> String {
    let mut v = serde_json::from_str(REDEEM).unwrap();
    f(&mut v);
    code(input(&v.to_string(), Some(NETWORK_LIMIT)).and_then(|mut e| e.execute()))
}

#[test]
fn runs_transactions_signed_by_the_sdk() {
    for (json, expected, units, sig_ops) in [
        (REDEEM, "", 100335, 1),
        (include_str!("fixtures/refund_valid.json"), "", 100270, 1),
        (include_str!("fixtures/redeem_v1_compute_budget.json"), "", 100335, 1),
        (include_str!("fixtures/redeem_blocked_bytes_in_secret.json"), "", 100335, 1),
        (include_str!("fixtures/redeem_wrong_secret.json"), "VerifyError", 334, 0),
        (include_str!("fixtures/refund_early.json"), "UnsatisfiedLockTime", 269, 0),
    ] {
        for limit in [None, Some(NETWORK_LIMIT)] {
            let mut engine = input(json, limit).unwrap();
            assert_eq!(code(engine.execute()), expected);
            assert_eq!((engine.used_script_units().unwrap(), engine.used_sig_ops().unwrap()), (units, sig_ops));
        }
    }
}

/// The README gives this formula, because the caller has to pass the limit.
#[test]
fn documented_network_limit_is_correct() {
    use kaspa_consensus_core::{
        mass::{ComputeBudget, SigopCount},
        tx::ComputeCommit,
    };
    for n in [0u8, 1, 2, 255] {
        assert_eq!(ComputeCommit::from(SigopCount(n)).allowed_script_units().0, n as u64 * 100_000 + 9_999);
    }
    for n in [0u16, 1, 10, u16::MAX] {
        assert_eq!(ComputeCommit::from(ComputeBudget(n)).allowed_script_units().0, n as u64 * 10_000 + 9_999);
    }
}

#[test]
fn limits_and_flags_are_applied() {
    assert_eq!(code(input(REDEEM, Some(100334)).unwrap().execute()), "ExceededCommittedScriptUnits");
    input(REDEEM, Some(100335)).unwrap().execute().unwrap();
    // Push 2 bytes, then OpDup OpDrop: the copy costs 2 units.
    assert_eq!(code(script("02abcd7675", Some(1)).execute()), "ExceededCommittedScriptUnits");
    script("02abcd7675", Some(2)).execute().unwrap();

    let flags = EngineFlags { sigop_script_units: ScriptUnits(7) };
    let mut engine = Engine::from_transaction_input(REDEEM, 0, flags, None).unwrap();
    engine.execute().unwrap();
    assert_eq!(engine.used_script_units().unwrap(), 335 + 7);
}

#[test]
fn rejects_tampering_and_bad_arguments() {
    assert_eq!(mutate(|_| ()), "");
    assert_ne!(mutate(|v| v["outputs"][0]["value"] = "1".into()), "");
    assert_ne!(mutate(|v| v["inputs"][0]["utxo"]["amount"] = "1".into()), "");
    assert_eq!(code(input("{", None)), "InvalidArgument");
    assert_eq!(mutate(|v| v["lockTime"] = "-1".into()), "InvalidArgument");
    assert_eq!(mutate(|v| v["inputs"][0]["computeBudget"] = 1.into()), "InvalidArgument");
    assert_eq!(mutate(|v| v["inputs"] = json!([])), "InvalidArgument");
    for bad in [json!(8), json!({ "version": 0, "script": "51" }), json!("0"), json!("zzzz")] {
        assert_eq!(mutate(|v| v["inputs"][0]["utxo"]["scriptPublicKey"] = bad.clone()), "InvalidArgument", "{bad}");
        assert_eq!(mutate(|v| v["outputs"][0]["scriptPublicKey"] = bad.clone()), "InvalidArgument", "{bad}");
    }
}

#[test]
fn covenant_context_reaches_the_engine() {
    let run = |utxo_has_id: bool, authorizing_input: u16| {
        mutate(|v| {
            let id = "22".repeat(32);
            v["version"] = 1.into();
            v["inputs"][0]["sigOpCount"] = 0.into();
            v["inputs"][0]["signatureScript"] = "".into();
            // OpTxInputIndex OpAuthOutputCount Op1 OpNumEqual: false with an empty context.
            v["inputs"][0]["utxo"]["scriptPublicKey"] = "0000b9cb519c".into();
            if utxo_has_id {
                v["inputs"][0]["utxo"]["covenantId"] = id.clone().into();
            }
            v["outputs"][0]["covenant"] = json!({ "authorizingInput": authorizing_input, "covenantId": id });
        })
    };
    assert_eq!(run(true, 0), "");
    assert_eq!(run(false, 0), "CovenantsError");
    assert_eq!(run(true, 9), "CovenantsError");
}

#[test]
fn standalone_script() {
    let mut engine = script("515293", None); // 1 + 2
    engine.execute().unwrap();
    assert_eq!(engine.stacks().unwrap(), stacks(&[], &[])); // execute removes the result
    assert_eq!(code(script("00", None).execute()), "EvalFalse");
    assert_eq!(code(script("20ff", None).execute()), "MalformedPush");
    // OpCheckSig needs a transaction.
    assert_ne!(code(script(&format!("41{}20{}ac", "00".repeat(65), "00".repeat(32)), None).execute()), "");
}

#[test]
fn execute_and_return_stacks_consumes_the_engine() {
    let mut engine = script("515293", None);
    engine.with_opcode_execution_log_buffer().unwrap();
    assert_eq!(engine.execute_and_return_stacks().unwrap(), stacks(&["03"], &[]));
    assert_eq!(engine.opcode_execution_log().lines().count(), 3);
    assert_eq!(code(engine.execute_and_return_stacks()), "EngineConsumed");
    assert_eq!(code(engine.execute()), "EngineConsumed");
    assert_eq!(code(step(&mut engine, "51")), "EngineConsumed");
    assert_eq!(code(engine.stacks()), "EngineConsumed");
    assert_eq!(code(engine.is_executing()), "EngineConsumed");
    assert_eq!(code(engine.used_sig_ops()), "EngineConsumed");
    assert_eq!(code(engine.used_script_units()), "EngineConsumed");
    assert_eq!(code(engine.with_opcode_execution_log_buffer()), "EngineConsumed");
    // A false result is returned, not reported as a failure.
    assert_eq!(script("00", None).execute_and_return_stacks().unwrap(), stacks(&[""], &[]));
}

#[test]
fn executes_opcodes_one_by_one() {
    let mut engine = Engine::new(EngineFlags::default());
    assert_eq!(code(engine.execute()), "NoScripts");
    for opcode in ["02abcd", "51", "6b"] {
        step(&mut engine, opcode).unwrap(); // the last one is OpToAltStack
    }
    assert_eq!(engine.stacks().unwrap(), stacks(&["abcd"], &["01"]));
    step(&mut engine, "00").unwrap();
    step(&mut engine, "63").unwrap(); // OpIf on false
    assert!(!engine.is_executing().unwrap());
    step(&mut engine, "52").unwrap(); // skipped
    step(&mut engine, "67").unwrap(); // OpElse
    assert!(engine.is_executing().unwrap());
    assert_eq!(engine.stacks().unwrap(), stacks(&["abcd"], &["01"]));
    assert_eq!(code(step(&mut engine, "")), "InvalidArgument");
    assert_eq!(code(step(&mut engine, "5151")), "InvalidArgument");
    assert_eq!(code(step(&mut engine, "02ab")), "MalformedPush");
}

#[test]
fn logs_opcodes_only_when_asked() {
    let mut engine = input(REDEEM, None).unwrap();
    engine.execute().unwrap();
    assert_eq!(engine.opcode_execution_log(), "");

    let mut engine = input(REDEEM, None).unwrap();
    engine.with_opcode_execution_log_buffer().unwrap();
    engine.with_opcode_execution_log_buffer().unwrap();
    engine.execute().unwrap();
    let log = engine.opcode_execution_log();
    assert!(log.lines().all(|l| l.starts_with("Executing opcode: ")), "{log}");
    assert!(log.contains("OpBlake2b") && log.contains("OpSHA256") && log.contains("OpCheckSig"), "{log}");
}

#[test]
fn zero_knowledge_and_chain_opcodes_behave_as_in_rust() {
    // The proof comes from Kaspa's own tests.
    let groth16 = hex::encode(helpers::build_groth_script());
    assert_eq!(groth16, include_str!("fixtures/groth16_script.hex").trim());
    script(&groth16, None).execute().unwrap();
    assert_ne!(code(input(include_str!("fixtures/zk_without_proof.json"), None).unwrap().execute()), "");
    // OpChainblockSeqCommit needs access to the chain, which this package does not provide.
    assert_eq!(code(script("d4", None).execute()), "InvalidOpcode");
}

#[test]
fn disassembles_the_redeem_script() {
    let tx: Value = serde_json::from_str(REDEEM).unwrap();
    let script = tx["inputs"][0]["signatureScript"].as_str().unwrap();
    let text = kaspa_txscript_engine_wasm::disassemble_script(&script[script.find("6382").unwrap()..]).ok().unwrap();
    assert!(text.contains("OpSHA256") && text.contains("OpCheckLockTimeVerify"), "{text}");
}

#[test]
fn engine_version_matches_the_locked_crate() {
    let locked = format!("name = \"kaspa-txscript\"\nversion = \"{}\"\n", kaspa_txscript_engine_wasm::engine_version());
    assert!(include_str!("../Cargo.lock").replace("\r\n", "\n").contains(&locked));
}
