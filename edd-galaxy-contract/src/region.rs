//! Reference classifier contract: actual X/Z, upstream Rust operation order.
use crate::PositionLy;
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Map {
	regionmap: Vec<Vec<(u32, u8)>>,
}

#[expect(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	reason = "the floored row coordinate is checked to be in 0..2048"
)]
/// # Panics
/// Panics if the compiled-in region map is malformed.
pub fn region(position: PositionLy) -> Option<u8> {
	static MAP: OnceLock<Map> = OnceLock::new();
	if ![position.x, position.y, position.z]
		.iter()
		.all(|v| v.is_finite())
	{
		return None;
	}
	// Preserve operation order: dividing by (4096/83) disagrees at some edges.
	let x = ((position.x - -49985.) * 83. / 4096.).floor();
	let z = ((position.z - -24105.) * 83. / 4096.).floor();
	if !(0. ..2048.).contains(&x) || !(0. ..2048.).contains(&z) {
		return None;
	}
	let map = MAP.get_or_init(|| {
		serde_json::from_str(include_str!(
			"../../assets/elite-dangerous-region-map/RegionMapData.json"
		))
		.expect("checked pinned map")
	});
	let mut end = 0;
	for &(width, region) in &map.regionmap[z as usize] {
		end += width;
		if x < f64::from(end) {
			return (region != 0).then_some(region);
		}
	}
	None
}
