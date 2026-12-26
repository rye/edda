//! Reading JSON from sources that add fields without notice.
use serde::de::{Deserialize, Deserializer, Error, Visitor};
use std::{borrow::Cow, fmt};

/// A string that borrows from the input if it has no escapes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Text<'a>(pub Cow<'a, str>);

impl std::ops::Deref for Text<'_> {
	type Target = str;

	fn deref(&self) -> &str {
		&self.0
	}
}

impl<'de: 'a, 'a> Deserialize<'de> for Text<'a> {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		struct TextVisitor;
		impl<'de> Visitor<'de> for TextVisitor {
			type Value = Text<'de>;

			fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
				formatter.write_str("a string")
			}

			fn visit_borrowed_str<E: Error>(self, v: &'de str) -> Result<Self::Value, E> {
				Ok(Text(Cow::Borrowed(v)))
			}

			fn visit_str<E: Error>(self, v: &str) -> Result<Self::Value, E> {
				Ok(Text(Cow::Owned(v.to_owned())))
			}
		}
		deserializer.deserialize_str(TextVisitor)
	}
}

/// Pairs of an object whose keys are data, such as the shares of materials.
#[derive(Clone, Debug)]
pub(crate) struct Pairs<'a, T>(pub Vec<(Text<'a>, T)>);

impl<'de: 'a, 'a, T: Deserialize<'de>> Deserialize<'de> for Pairs<'a, T> {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		struct PairsVisitor<T>(std::marker::PhantomData<T>);
		impl<'de, T: Deserialize<'de>> Visitor<'de> for PairsVisitor<T> {
			type Value = Pairs<'de, T>;

			fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
				formatter.write_str("an object")
			}

			fn visit_map<A: serde::de::MapAccess<'de>>(
				self,
				mut map: A,
			) -> Result<Self::Value, A::Error> {
				let mut pairs = Vec::with_capacity(map.size_hint().unwrap_or_default());
				while let Some(pair) = map.next_entry()? {
					pairs.push(pair);
				}
				Ok(Pairs(pairs))
			}
		}
		deserializer.deserialize_map(PairsVisitor(std::marker::PhantomData))
	}
}

/// Defines a type for a JSON object. Every field is optional, `null` counts as
/// absent but is remembered in `nulls`, and fields that the type does not list end
/// up in `unmapped`. `ignore` lists fields that the model leaves out on purpose.
macro_rules! source {
	($(
		$(#[$doc:meta])*
		struct $name:ident { $($key:literal => $field:ident: $type:ty,)* }
		$(ignore $($ignored:literal),+;)?
	)*) => {$(
		$(#[$doc])*
		#[derive(Debug, Default)]
		pub(crate) struct $name<'a> {
			$(pub $field: Option<$type>,)*
			pub unmapped: Vec<(Box<str>, serde_json::Value)>,
			pub nulls: Vec<&'static str>,
			marker: std::marker::PhantomData<&'a ()>,
		}

		impl<'de: 'a, 'a> serde::Deserialize<'de> for $name<'a> {
			fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
				struct Fields;
				impl<'de> serde::de::Visitor<'de> for Fields {
					type Value = $name<'de>;

					fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
						f.write_str("an object")
					}

					fn visit_map<A: serde::de::MapAccess<'de>>(
						self,
						mut map: A,
					) -> Result<Self::Value, A::Error> {
						let mut found = $name::default();
						while let Some(key) = map.next_key::<crate::source::Text<'de>>()? {
							match &*key {
								$($key => {
									found.$field = map
										.next_value()
										.map_err(|error| crate::source::within($key, &error))?;
									if found.$field.is_none() {
										found.nulls.push($key);
									}
								})*
								$($($ignored)|+ => {
									map.next_value::<serde::de::IgnoredAny>()?;
								})?
								_ => {
									let value = map.next_value::<serde_json::Value>()?;
									if !value.is_null() {
										found.unmapped.push(((&*key).into(), value));
									}
								}
							}
						}
						Ok(found)
					}
				}
				deserializer.deserialize_map(Fields)
			}
		}
	)*};
}
pub(crate) use source;

/// Names the field in which an error occurred.
pub(crate) fn within<E: Error>(key: &str, error: &E) -> E {
	E::custom(format_args!("{key}: {error}"))
}
