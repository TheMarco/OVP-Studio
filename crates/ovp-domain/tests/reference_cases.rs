//! CMD-001. OVP_KIT_PYTHON points at a Python with the V4 kit requirements.
use ovp_domain::ProjectReducer;
use ovp_format::{digest_serialize, parse_dto, Receipt};
use serde_json::Value;
use std::{collections::BTreeMap, process::Command};

#[test]
#[ignore = "requires Python and the kit jsonschema package"]
fn compare_kit_transactions() {
    let python = std::env::var("OVP_KIT_PYTHON").unwrap_or_else(|_| "python3".into());
    let result = Command::new(python)
        .args(["-B", "tests/reference_cases.py"])
        .env("OVP_FULL_10K", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut models = BTreeMap::new();
    let mut count = 0;
    for line in result
        .stdout
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
    {
        let v: Value = serde_json::from_slice(line).unwrap();
        let id = v["model"].as_u64().unwrap();
        if let Some(initial) = v.get("initial") {
            let p = parse_dto(&initial.to_string()).unwrap();
            models.insert(
                id,
                ProjectReducer::new(p, v["branch"].as_str().unwrap()).unwrap(),
            );
            continue;
        }
        let model = models.get_mut(&id).unwrap();
        if let Some(expected) = v["restore"].as_i64() {
            model.restore(expected).unwrap();
            assert_eq!(digest_serialize(&model.project).unwrap(), v["digest"]);
            continue;
        }
        count += 1;
        let output = parse_dto(&v["tx"].to_string()).and_then(|tx| {
            model.submit(
                &tx,
                v["actor"].as_str().unwrap(),
                v["dry"].as_bool().unwrap(),
                v["revision"].as_i64(),
            )
        });
        if let Some(error) = v["error"].as_str() {
            assert_eq!(
                output.unwrap_err().code.as_str(),
                error,
                "request {count} in model {id}"
            );
        } else {
            let expected: Receipt = serde_json::from_value(v["receipt"].clone()).unwrap();
            let mut actual =
                output.unwrap_or_else(|e| panic!("request {count} in model {id}: {e}"));
            actual.timestamp = expected.timestamp.clone();
            assert_eq!(actual, expected, "request {count} in model {id}");
        }
    }
    assert!(count >= 36);
    eprintln!("Compared {count} submissions from 36 kit tests");
}
