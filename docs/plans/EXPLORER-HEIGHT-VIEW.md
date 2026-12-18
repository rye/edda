# Draw measured height bands in Realistic 3D

Proposed change, dependent on the [height format](EXPLORER-HEIGHT-FORMAT.md).
The current [renderer](../../apps/edda-ui/src/next/explorer/webgl.ts)
estimates vertical structure from two height moments. A measured gap
between two layers should stay visible when the camera approaches the
galactic plane.

## Approach

Teach the [manifest endpoint](../../apps/edda-ui/src/explorer.ts) to select
the newest compatible ready generation. Keep requests without a format
preference on format 1 during the transition. New clients can request
support for both formats. Bind the [decoder](../../apps/edda-ui/src/next/explorer/tile-format.ts)
and [cache](../../apps/edda-ui/src/next/explorer/tile-cache.ts) to the
returned generation and format. Preserve the snapshot fallback.

Use measured bands for Realistic 3D on WebGL and the
[CPU](../../apps/edda-ui/src/next/explorer/splat.ts). Use occupied height
bounds for culling. Merge adjacent bands when their projected spacing is
subpixel, preserving total weight. Budget the expanded work in
[tile selection](../../apps/edda-ui/src/next/explorer/select.ts) and keep a
coarser representation when the budget is full. Preserve the format 1
renderer for old generations. Keep the analytical views on cell summaries
until the format provides joint height and age counts.

## Acceptance

- With fixture manifests for both formats, old clients retain format 1,
  new clients can read either generation, and a wrong-format tile fails
  closed. Switching generations never mixes tiles. Test with synthetic
  responses before publishing any [new generation](EXPLORER-HEIGHT-BUILD.md).
- Render the two equal-moment fixtures at 89.9°, 60°, 30°, 15° and ±5°.
  The face-on views agree in total weight. At shallow pitch the two-layer
  fixture has a dimmer midplane than the central concentration. Verify both
  renderers and repeat the sweep in reverse to catch flicker.
- Tile refinement and band merging conserve counts. A far off-plane band
  stays visible when its cell mean is outside the view. Picking returns
  only real leaf identities. Density, age, stale share and 2D regression
  tests still pass.
- Record peak decoded bytes, submitted samples and frame intervals for
  the [same camera track](../../apps/edda-ui/README.md#realistic-3d-and-profiling)
  with each format. Confirm the worst-case fixture stays within documented
  draw and cache budgets without dropping an entire region.
