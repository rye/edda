//! Limits for the disk and the database: policy, measurement, admission and reservation.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection, Row, types::Json};
use std::path::{Path, PathBuf};
use std::sync::{
	Mutex, MutexGuard,
	atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

mod acquisition;
mod admission;
mod host_identity;
mod measured;
mod observation;
pub use acquisition::{
	AcquisitionReservation, RegisteredSources, Renewal, begin_acquisition,
	begin_renewable_acquisition, finish_acquisition, registered_resource_summary,
	renew_acquisition, require_measured_source, require_measured_source_file, validate_acquisition,
};
pub use admission::ResourceAdmission;
pub use host_identity::HostIdentity;
pub use measured::Measured;
pub use observation::{
	ResourceGrowth, ResourcePolicy, ResourceReservation, configure_resource_policy,
	local_resource_identity, observe_resources, release_resources, reserve_resources,
	resource_admission, resource_reservations,
};
use observation::{device, tree_bytes};
