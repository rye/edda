//! Center selection and retained-material query orchestration.
use crate::{Bridge, catalog};
use anyhow::{Context, Result};
use serde_json::{Value, json};
impl Bridge {
    pub(crate) async fn search(&self, args: &catalog::SearchArgs) -> Result<Value> {
        args.validate()?;
        let catalog = self.catalog.as_ref().context("catalog_unavailable: configure --catalog-database and --catalog-user with a restricted reader")?;
        if let Some(selector) = args.public_center_selector()? {
            return match catalog.resolve_center(&selector).await? {
                edda_search::PublicCenterResolution::Resolved {
                    position,
                    catalog_generation,
                    metadata,
                } => {
                    catalog
                        .search_at_generation(args, position, metadata, Some(catalog_generation))
                        .await
                }
                edda_search::PublicCenterResolution::Unavailable(value) => Ok(value),
            };
        }
        let (center, metadata) = if let Some(center) = &args.center_ly {
            (
                edda_domain::PositionLy {
                    x: center.x,
                    y: center.y,
                    z: center.z,
                }
                .validate()?,
                json!({"kind":"explicit_position"}),
            )
        } else {
            catalog::confirmed_center(&self.get_response("/v1/commander/context").await?)?
        };
        catalog.search(args, center, metadata).await
    }
}
