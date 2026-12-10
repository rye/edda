//! Preserve the source text used by existing durable bindings across the root
//! package move. Only the relocation spellings in these inputs are translated;
//! edits to the implementation still contribute to its fingerprint.
#[doc(hidden)]
#[macro_export]
macro_rules! bound_source {
	($path:literal) => {{
		static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
		TEXT.get_or_init(|| $crate::binding_source_text($path, include_str!($path)))
			.as_str()
	}};
}

pub fn binding_source_text(path: &str, source: &str) -> String {
	// Only these exact post-move blobs inherit the old representation. Future
	// source revisions are fingerprinted verbatim, even for a path-only edit.
	use sha2::{Digest, Sha256};
	let relocated = match path {
		"lib.rs" => "ba86a4b4d9483a69c357c76e8115b071cf2af4f9c75214695786761424c138b9",
		"region.rs" => "b66ef20b9413f2cdf30d6dd5dbddbcd62506094245aa1cc60398c607ca6a1fa8",
		"../lib.rs" => "95eef38b6d0dfee98f82026762779e8ed5cfc4633be5abba87b68b4535f3eb82",
		"legacy_conversion.rs" => {
			"564aed2724a4946bd8c8d45e398511bb7d4e9a5a5c9e97ac2d5ababb3d0b5775"
		}
		"market_context_index.rs" => {
			"8dad018c1741ee0dc355ad2f7f28697a8663319dfa2200b2e8f559d6d736d6fd"
		}
		"market_context_keys.rs" => {
			"7abfabbb5ff7183ae5e751d61d9bc14f0eb099e5e095cecd6f1d1aa28c2818c2"
		}
		"../../edda-commander/src/repository.rs" => {
			"25b4d3d21a8ebda87f29ae20dcd05025ac340c1e6f3a2a973aea7afd8b2a148c"
		}
		_ => return source.to_owned(),
	};
	// Git can materialize the same blob with CRLF on Windows. Reconstruct
	// the source with the checkout's line endings before handing it to the hash.
	let lf;
	let blob = if source.contains("\r\n") {
		lf = source.replace("\r\n", "\n");
		&lf
	} else {
		source
	};
	if format!("{:x}", Sha256::digest(blob)) != relocated {
		return source.to_owned();
	}
	let text = blob
		.replace("edda_galaxy_contract::bound_source!(", "include_str!(")
		.replace("crate::bound_source!(", "include_str!(")
		.replace("bound_source!(", "include_str!(");
	let legacy = match path {
		"lib.rs" => text
			.replace(
				"mod fingerprint_source;\n#[doc(hidden)]\npub use fingerprint_source::binding_source_text;\n",
				"",
			)
			.replace("\"../../assets/", "\"../../../assets/"),
		"region.rs" => text.replace("\"../../assets/", "\"../../../assets/"),
		"../lib.rs" => text.replace(
			"\"../../edda-galaxy-sync/",
			"\"../../../apps/edda-galaxy-sync/",
		),
		"market_context_index.rs" => text
			.replace(
				"\"../../edda-commander/",
				"\"../../../crates/edda-commander/",
			)
			.replace("\"../../migrations/", "\"../../../migrations/"),
		"market_context_keys.rs" => text.replace(
			"\"../../edda-journal-protocol/",
			"\"../../../crates/edda-journal-protocol/",
		),
		"../../edda-commander/src/repository.rs" => text
			.replace(
				"const PROFILE_MIGRATION: &str = include_str!",
				"const PROFILE_MIGRATION: &str =\n\tinclude_str!",
			)
			.replace("\"../../migrations/", "\"../../../migrations/"),
		_ => text,
	};
	if blob.len() != source.len() {
		legacy.replace("\n", "\r\n")
	} else {
		legacy
	}
}
