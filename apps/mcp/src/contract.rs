use super::*;
use std::sync::OnceLock;

type Validators = BTreeMap<String, (jsonschema::Validator, jsonschema::Validator)>;

/// Only compile the versioned, bundled catalog. Network and file resolvers are disabled.
fn validators() -> OvpResult<&'static Validators> {
    static CACHE: OnceLock<Result<Validators, String>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let catalog: Value =
                serde_json::from_str(EXPANDED_TOOLS_JSON).map_err(|e| e.to_string())?;
            let mut result = BTreeMap::new();
            for tool in catalog["tools"].as_array().ok_or("missing catalog")? {
                let name = tool["name"].as_str().ok_or("missing tool name")?;
                let compile = |key: &str| {
                    jsonschema::validator_for(&tool[key])
                        .map_err(|e| format!("invalid {name} {key}: {e}"))
                };
                result.insert(
                    name.to_owned(),
                    (compile("inputSchema")?, compile("outputSchema")?),
                );
            }
            Ok(result)
        })
        .as_ref()
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.clone()))
}

pub fn validate(name: &str, body: &Value, output: bool) -> OvpResult<()> {
    let (input, result) = validators()?
        .get(name)
        .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "unknown tool"))?;
    let schema = if output { result } else { input };
    schema.validate(body).map_err(|e| {
        OvpError::new(
            ErrorCode::SchemaInvalid,
            format!(
                "{name} {} at {}: {e}",
                if output { "output" } else { "input" },
                e.instance_path
            ),
        )
    })
}

/// Bind pages to the original window, actor and immutable snapshot or list state.
pub struct Page {
    pub offset: usize,
    binding: String,
}
impl Page {
    pub fn new(name: &str, args: &Value, grant: &Grant, state: &Value) -> OvpResult<Self> {
        let mut query = args.clone();
        let cursor = query.as_object_mut().and_then(|q| q.remove("cursor"));
        let binding = digest_json(&json!([name, query, grant.actor, grant.project_id, state]))?;
        let mut page = Self { offset: 0, binding };
        if let Some(cursor) = cursor {
            let (offset, binding) = cursor
                .as_str()
                .and_then(|s| s.split_once('.'))
                .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "invalid cursor"))?;
            page.offset = offset
                .parse()
                .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "invalid offset"))?;
            if page.offset == 0 || binding != page.binding {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "stale cursor or different request",
                ));
            }
        }
        Ok(page)
    }

    pub fn cursor(&self, offset: usize) -> String {
        format!("{offset}.{}", self.binding)
    }

    pub fn slice(&self, mut result: Value, field: &str, cap: usize) -> OvpResult<Value> {
        let rows = result[field]
            .as_array_mut()
            .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "invalid page"))?;
        if self.offset > rows.len() {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "offset out of range",
            ));
        }
        rows.drain(..self.offset);
        if rows.len() > cap {
            rows.truncate(cap);
            result["nextCursor"] = json!(self.cursor(self.offset + cap));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pages_cover_all_rows_and_reject_other_states_and_actors() {
        let actor = Grant::agent_default("editor", "film", 30);
        for name in [
            "project_diff",
            "proposal_list",
            "branch_compare",
            "timeline_query",
        ] {
            let state = json!([5, 8]);
            let mut query = json!({"branchId":"main"});
            let rows = json!({"items":[0,1,2,3,4]});
            let mut output = Vec::new();
            loop {
                let result = Page::new(name, &query, &actor, &state)
                    .unwrap()
                    .slice(rows.clone(), "items", 2)
                    .unwrap();
                output.extend(result["items"].as_array().unwrap().iter().cloned());
                let Some(next) = result.get("nextCursor") else {
                    break;
                };
                query["cursor"] = next.clone();
                assert!(Page::new(name, &query, &actor, &json!([5, 9])).is_err());
                assert!(Page::new(
                    name,
                    &query,
                    &Grant::agent_default("other", "film", 30),
                    &state
                )
                .is_err());
            }
            assert_eq!(json!(output), rows["items"]);
        }
    }
}
