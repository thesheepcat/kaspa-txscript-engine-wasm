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

/// Like `mutate`, but also corrects the ID, so that the rules after the ID check are reached.
fn mutate_with_id(f: impl Fn(&mut serde_json::Value)) -> Report {
    let id = mutate(&f).transaction_id.expect("parses");
    mutate(|v| {
        f(v);
        v["id"] = id.into();
    })
}

/// Replaces the contract with a script that anyone can spend, so that no signature is needed.
fn anyone_can_spend(v: &mut serde_json::Value, version: u16) {
    v["version"] = version.into();
    v["inputs"][0]["sigOpCount"] = 0.into();
    v["inputs"][0]["signatureScript"] = "".into();
    v["inputs"][0]["utxo"]["scriptPublicKey"] = "000051".into(); // OpTrue
}

const COVENANT_ID: &str = "2222222222222222222222222222222222222222222222222222222222222222";

#[test]
fn accepts_blocked_byte_values_inside_data() {
    let json = include_str!("fixtures/redeem_blocked_bytes_in_secret.json");
    assert!(json.contains("a6d4a6d4"));
    let r = validate_transaction(json);
    assert!(r.valid, "{r:?}");
}

#[test]
fn accepts_version_1_with_compute_budget() {
    let r = validate_transaction(include_str!("fixtures/redeem_v1_compute_budget.json"));
    assert!(r.valid, "{r:?}");
    assert_eq!(r.inputs[0].allowed_script_units, "109999");
}

#[test]
fn blocks_opcodes_in_every_script_and_in_branches_that_do_not_run() {
    for opcode in ["a6", "d4"] {
        // OpTrue OpFalse OpIf <opcode> OpEndIf
        let r = mutate_with_id(|v| {
            anyone_can_spend(v, 0);
            v["inputs"][0]["utxo"]["scriptPublicKey"] = format!("0000510063{opcode}68").into();
        });
        assert_eq!(code(&r), Some(Code::BlockedOpcode), "UTXO script, {opcode}");
        let r = mutate(|v| v["inputs"][0]["signatureScript"] = opcode.into());
        assert_eq!(code(&r), Some(Code::BlockedOpcode), "signature script, {opcode}");
        let r = mutate(|v| v["inputs"][0]["signatureScript"] = format!("05510063{opcode}68").into());
        assert_eq!(code(&r), Some(Code::BlockedOpcode), "redeem script, {opcode}");
    }
}

#[test]
fn rejects_transactions_that_consensus_never_accepts() {
    assert!(mutate_with_id(|v| anyone_can_spend(v, 0)).valid);
    assert!(mutate_with_id(|v| anyone_can_spend(v, 1)).valid);
    let check = |name: &str, f: &dyn Fn(&mut serde_json::Value)| {
        assert_eq!(code(&mutate_with_id(f)), Some(Code::InvalidTransaction), "{name}");
    };
    check("unknown version", &|v| anyone_can_spend(v, 2));
    check("same UTXO twice", &|v| {
        anyone_can_spend(v, 0);
        let input = v["inputs"][0].clone();
        v["inputs"].as_array_mut().unwrap().push(input);
    });
    check("output of 0", &|v| {
        anyone_can_spend(v, 0);
        v["outputs"][0]["value"] = "0".into();
    });
    check("no inputs", &|v| v["inputs"] = serde_json::json!([]));
    check("no outputs", &|v| v["outputs"] = serde_json::json!([]));
    check("amount overflow", &|v| {
        let mut output = v["outputs"][0].clone();
        output["value"] = u64::MAX.to_string().into();
        v["outputs"].as_array_mut().unwrap().push(output);
    });
}

#[test]
fn checks_covenants() {
    let with_covenant = |version: u16, utxo_has_id: bool, authorizing_input: u16| {
        mutate_with_id(|v| {
            anyone_can_spend(v, version);
            // OpTxInputIndex OpAuthOutputCount Op1 OpNumEqual: true only if the covenant context reaches the engine.
            v["inputs"][0]["utxo"]["scriptPublicKey"] = "0000b9cb519c".into();
            if utxo_has_id {
                v["inputs"][0]["utxo"]["covenantId"] = COVENANT_ID.into();
            }
            v["outputs"][0]["covenant"] = serde_json::json!({ "authorizingInput": authorizing_input, "covenantId": COVENANT_ID });
        })
    };
    let r = with_covenant(1, true, 0);
    assert!(r.valid, "{r:?}");
    assert_eq!(code(&with_covenant(0, true, 0)), Some(Code::InvalidTransaction), "version 0");
    assert_eq!(code(&with_covenant(1, false, 0)), Some(Code::InvalidTransaction), "wrong genesis ID");
    assert_eq!(code(&with_covenant(1, true, 9)), Some(Code::InvalidTransaction), "input out of bounds");
}

#[test]
fn script_public_key_must_be_a_hex_string() {
    for bad in [serde_json::json!(8), serde_json::json!({ "version": 0, "script": "51" }), "0".into(), "zzzz".into()] {
        assert_eq!(code(&mutate(|v| v["inputs"][0]["utxo"]["scriptPublicKey"] = bad.clone())), Some(Code::InvalidJson), "{bad}");
        assert_eq!(code(&mutate(|v| v["outputs"][0]["scriptPublicKey"] = bad.clone())), Some(Code::InvalidJson), "{bad}");
    }
}

#[test]
fn disassembles_the_redeem_script() {
    let tx: serde_json::Value = serde_json::from_str(REDEEM).unwrap();
    let script = tx["inputs"][0]["signatureScript"].as_str().unwrap();
    let redeem_script = &script[script.find("6382").unwrap()..];
    let text = kaspa_txscript_engine_wasm::disassemble_script(redeem_script).ok().unwrap();
    assert!(text.contains("OpSHA256") && text.contains("OpCheckLockTimeVerify"), "{text}");
}

#[test]
fn engine_version_matches_the_locked_crate() {
    let locked = format!("name = \"kaspa-txscript\"\nversion = \"{}\"\n", kaspa_txscript_engine_wasm::engine_version());
    assert!(include_str!("../Cargo.lock").replace("\r\n", "\n").contains(&locked));
}
