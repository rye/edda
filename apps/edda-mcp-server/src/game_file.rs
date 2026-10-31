use anyhow::{Context, Result, ensure};
use rmcp::schemars;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Args {
    /// Game JSON basename, for example Market.json, Status.json or Cargo.json.
    pub name: String,
    /// Optional immutable market snapshot ID from list_market_snapshots. Requires Market.json.
    pub snapshot_id: Option<String>,
    /// Optional top-level field to read (e.g. Items for market rows).
    pub field: Option<String>,
    /// Offset applied to top-level arrays, including a selected array field.
    pub offset: Option<usize>,
    /// At most 100 array elements; defaults to 25.
    pub limit: Option<usize>,
}

pub(crate) fn view(source: Value, args: &Args) -> Result<Value> {
    let snapshot = &source["snapshot"];
    let content = snapshot["content"]
        .as_str()
        .context("missing snapshot content")?;
    let mut data: Value = serde_json::from_str(content).context("invalid snapshot content")?;
    if let Some(field) = &args.field {
        ensure!(field.len() <= 100, "invalid field");
        data = data.get(field).cloned().context("field not reported")?;
    }
    let offset = args.offset.unwrap_or(0);
    let limit = args.limit.unwrap_or(25);
    ensure!((1..=100).contains(&limit), "limit must be 1..100");
    let mut pages = serde_json::Map::new();
    fn page(
        data: &mut Value,
        name: &str,
        offset: usize,
        limit: usize,
        pages: &mut serde_json::Map<String, Value>,
    ) {
        if let Some(values) = data.as_array_mut() {
            let total = values.len();
            *values = values.iter().skip(offset).take(limit).cloned().collect();
            pages.insert(name.into(), json!({"total":total,"offset":offset,"returned":values.len(),"has_more":offset.saturating_add(values.len()) < total}));
        }
    }
    if let Some(fields) = data.as_object_mut() {
        for (name, value) in fields {
            page(value, name, offset, limit, &mut pages);
        }
    } else {
        page(
            &mut data,
            args.field.as_deref().unwrap_or("data"),
            offset,
            limit,
            &mut pages,
        );
    }
    Ok(
        json!({"name":snapshot["name"],"sha256":snapshot["sha256"],"captured_at_unix":snapshot["captured_at_unix"],"received_at_unix":source["received_at_unix"],"retention":source.get("retention").cloned().unwrap_or(json!("latest_observed_version")),"caveat":"Use the game timestamp and station/system identity inside data; capture/receipt time does not establish current game state. Array pages are bounded; no trade-profit inference.","field":args.field,"pages":pages,"data":data}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn market_pages_preserve_unsigned_ids_and_source_metadata() {
        let source = json!({"snapshot":{"name":"Market.json","content":"{\"MarketID\":18446744073709551615,\"Items\":[1,2,3]}"},"received_at_unix":10});
        let mut args = Args {
            name: "Market.json".into(),
            snapshot_id: None,
            field: None,
            offset: Some(1),
            limit: Some(1),
        };
        let output = view(source.clone(), &args).unwrap();
        assert_eq!(output["data"]["MarketID"].as_u64(), Some(u64::MAX));
        assert_eq!(output["data"]["Items"], json!([2]));
        assert_eq!(output["pages"]["Items"]["has_more"], true);
        args.field = Some("Items".into());
        assert_eq!(view(source, &args).unwrap()["data"], json!([2]));
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MarketQuery {
    /// Optional exact market ID as a decimal string; station names are descriptive labels.
    pub market_id: Option<String>,
    pub offset: Option<usize>,
    /// At most 100 observations; defaults to 25, ordered by reported game timestamp.
    pub limit: Option<usize>,
}
