use ovp_domain::reducer::validate_transaction_value;
use ovp_format::{ErrorCode, SCHEMA_VERSION, V5_SCHEMA_VERSION};
use serde_json::json;

// A separate test binary keeps the schema caches cold until this small-stack
// thread runs, as on the first background import in the native editor.
#[test]
fn first_edit_on_a_small_worker_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            for version in [V5_SCHEMA_VERSION, SCHEMA_VERSION] {
                let mut tx = json!({
                    "apiVersion": version, "projectId": "movie", "branchId": "draft",
                    "baseRevision": 0, "transactionId": "remove_take", "description": "Remove take",
                    "operations": [{"op": "asset.remove", "assetId": "take"}]
                });
                validate_transaction_value(&tx).unwrap();
                tx["operations"][0]["assetId"] = json!(false);
                assert_eq!(
                    validate_transaction_value(&tx).unwrap_err().code,
                    ErrorCode::SchemaInvalid
                );
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
