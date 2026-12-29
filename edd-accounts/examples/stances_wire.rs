//! Emit the serialized stances response contract and synthetic fixtures, without a server.
use edd_accounts::StancesResponse;
use schemars::{JsonSchema, generate::SchemaSettings};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

/// A synthetic wire contract for exercising schema generation.
#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Example {
	WithDetails {
		#[serde(rename = "decimalId")]
		decimal_id: String,
		nullable: Option<String>,
		#[serde(skip_serializing_if = "Option::is_none")]
		#[schemars(with = "String")]
		// When present, Some(String) cannot serialize to null.
		optional: Option<String>,
	},
	Empty,
}

fn main() -> anyhow::Result<()> {
	let schema = SchemaSettings::draft2020_12()
		.for_serialize()
		.into_generator();
	let stances = schema.into_root_schema_for::<StancesResponse>();
	let example = SchemaSettings::draft2020_12()
		.for_serialize()
		.into_generator()
		.into_root_schema_for::<Example>();
	let list = serde_json::from_value(json!([
		{"kind":"power", "name":"edmund_mahon", "side":"support"},
		{"kind":"superpower", "name":"alliance", "side":"neither"},
		{"kind":"faction", "name":"Example Union", "side":"oppose"},
	]))?;
	let fixtures = [
		StancesResponse::browser("synthetic".into()),
		StancesResponse::account(Uuid::nil(), "synthetic".into(), vec![]),
		StancesResponse::account(Uuid::nil(), "synthetic".into(), list),
	];
	let example_fixtures = [
		Example::WithDetails {
			decimal_id: "9007199254740993".into(),
			nullable: None,
			optional: None,
		},
		Example::WithDetails {
			decimal_id: "9007199254740993".into(),
			nullable: Some("yes".into()),
			optional: Some("yes".into()),
		},
		Example::Empty,
	];
	println!(
		"{}",
		serde_json::to_string_pretty(&json!({
			"stances": stances, "example": example, "fixtures": fixtures, "exampleFixtures": example_fixtures,
		}))?
	);
	Ok(())
}
