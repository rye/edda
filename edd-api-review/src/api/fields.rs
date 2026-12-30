//! The fields of a type that its callers can read.
use super::name;
use rustdoc_types::{Crate, Id, Item, ItemEnum, StructKind, Type, VariantKind, Visibility};

/// See [`super::Api::public_fields`].
pub(super) fn public<'a>(description: &'a Crate, item: &'a Item) -> Vec<(String, &'a Type)> {
	let find = |id: &Id| description.index.get(id);
	match &item.inner {
		ItemEnum::Struct(kind) => {
			let ids: Vec<_> = match &kind.kind {
				StructKind::Unit => Vec::new(),
				// A private tuple field is `None`. A private named field is left out.
				StructKind::Tuple(ids) => ids.iter().flatten().collect(),
				StructKind::Plain { fields, .. } => fields.iter().collect(),
			};
			ids.into_iter()
				.filter_map(find)
				.filter(|field| field.visibility == Visibility::Public)
				.filter_map(field)
				.collect()
		}
		ItemEnum::Union(kind) => kind
			.fields
			.iter()
			.filter_map(find)
			.filter(|field| field.visibility == Visibility::Public)
			.filter_map(field)
			.collect(),
		ItemEnum::Enum(kind) => kind
			.variants
			.iter()
			.filter_map(find)
			.flat_map(|variant| {
				// These are as public as the variant.
				let fields = variant_fields(variant).into_iter().filter_map(find);
				fields
					.filter_map(field)
					.map(|(field, kind)| (format!("{}::{field}", name(variant)), kind))
			})
			.collect(),
		ItemEnum::TypeAlias(alias) => vec![(String::new(), &alias.type_)],
		_ => Vec::new(),
	}
}

fn variant_fields(variant: &Item) -> Vec<&Id> {
	match &variant.inner {
		ItemEnum::Variant(variant) => match &variant.kind {
			VariantKind::Plain => Vec::new(),
			VariantKind::Tuple(ids) => ids.iter().flatten().collect(),
			VariantKind::Struct { fields, .. } => fields.iter().collect(),
		},
		_ => Vec::new(),
	}
}

fn field(item: &Item) -> Option<(String, &Type)> {
	match &item.inner {
		ItemEnum::StructField(kind) => Some((name(item).to_owned(), kind)),
		_ => None,
	}
}
