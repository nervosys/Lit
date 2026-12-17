# CAD Assembly Review & Visual Surface Diffing

IronVCS includes a pure-Rust CAD assembly comparison, validation, software
surface-diff renderer, and PR review workflow compatible with the
`review.json` v1 + `model.glb` bundle contract (inspired by
[`cad-ci`](https://github.com/peteoxenham/cad-ci)).

Everything executes locally inside the `ironvcs` binary — no CAD kernel,
browser, GPU driver, Node.js, or Python runtime is required.

## Bundle Format

A CAD bundle is a committed directory containing two regular (non-symlink) files:

| File | Required | Role |
| --- | --- | --- |
| `review.json` | yes | Schema version `1` assembly metadata: solid bounds, bores/holes, owning components, overlaps, gaps, component source fingerprints, shared parameters, literal feature inputs, axis-aligned cylinder walls, and optional STEP/native `exchanges`. |
| `model.glb` | yes | glTF 2.0 binary scene in Z-up millimetres (`scale: [0.001, 0.001, 0.001]`, root rotation `[-1/sqrt(2), 0, 0, 1/sqrt(2)]`), one named mesh and child node per solid with no extra transforms. |

Example `review.json`:

```json
{
  "version": 1,
  "solids": {
    "bracket": {
      "bounds": { "min": [0, 0, 0], "max": [10, 4, 2] },
      "holes": [{ "diameter": 6.5 }]
    }
  },
  "owners": { "bracket": "frame" },
  "overlaps": [["bracket", "bolt", 0.0]],
  "gaps": [["bracket", "cover", 1.2]],
  "components": { "frame": "source-fingerprint" },
  "parameters": { "pitch": "32 mm" },
  "inputs": [["bracket_bar", "bracket", "cut-diameter", 8.0]],
  "walls": { "pin": [2, 0, 0, 3] },
  "exchanges": { "reconciled": true, "worst_bbox_mm": 0.0 }
}
```

## Validation & Safety Gates

Every bundle load enforces:

- **Strict JSON**: rejects duplicate object keys, unknown fields, missing required fields, non-finite numbers, invalid identifier characters, and symlinks.
- **GLB ↔ `review.json` reconciliation**: solid names and mesh names must match 1:1; every mesh's vertex bounding box must match its accessor `min`/`max` and lie within **0.33 mm** of the reported bounds in `review.json` (an export tolerance, not a fit tolerance).
- **Exact exchange gate (`exchanges`)**: when present, `reconciled` must be `true` and `worst_bbox_mm` must be in `[0.0, 0.05]`; otherwise validation refuses before any picture is drawn. Omit `exchanges` only for mesh-only reviews.
- **Order-independent mesh signatures**: common solids whose bounds and bores did not change are compared by sorting vertex coordinate byte triples per triangle and hashing the sorted triangle set with SHA-256 (`shape` / `mesh only`).
- **Orthographic surface-diff rendering**: 2× supersampled 1080×720 RGB PNGs with coral former surfaces, teal revised surfaces, and neutral gray matched surfaces at a **0.001 mm** viewing-ray display threshold (display noise filter, not a measured clearance). Axis-aligned cylinder walls stay gray only when both revisions declare the same `walls` spec and both meshes pass full unrolled cylindrical topology checks. Single-component edits also render an assembly context view (`context.png`, with x-ray tint when >80% occluded) and a 24-viewpoint detail close-up (`detail.png`) for subtle `shape`-only or `bores`-only edits.
- **Trust-boundary Markdown rebuilding**: `ironvcs cad comment` reconstructs PR review Markdown strictly from a validated `manifest.json`, rejecting arbitrary paths, bad attachment URLs, or oversize comments (>60,000 bytes), and always ends with:
  `Reference CAD only. This comparison cannot verify physical fit or authorize fabrication.`

## Commands

```bash
# Validate a CAD bundle directory
ironvcs cad validate cad/assembly

# Compare two bundle directories and write manifest.json, comment.md, and PNGs
ironvcs cad compare before/cad after/cad --out review-out --title Wheel

# Compare two committed revisions directly inside an IronVCS repository
ironvcs cad review cad/assembly --base main --head feature/caliper --out review-out

# Review and post/update the comment directly on a local IronVCS Pull Request
ironvcs cad review cad/assembly --pr 1 --out review-out

# Rebuild safe PR Markdown strictly from manifest.json across CI trust boundaries
ironvcs cad comment review-out/manifest.json --title Wheel --out trusted-comment.md
```

## GitHub Actions Two-Workflow CI Templates

Ready-to-use workflow templates live in [`templates/cad-review.yml`](../templates/cad-review.yml)
and [`templates/cad-comment.yml`](../templates/cad-comment.yml):

1. `cad-review.yml` runs on `pull_request` with `contents: read`, zero secrets, and fork rejection, uploading `manifest.json` and rendered PNGs.
2. `cad-comment.yml` runs via `workflow_run` on the default branch, ignores any untrusted Markdown from the PR job, rebuilds the comment via `ironvcs cad comment`, and creates or updates the `<!-- cad-ci -->` (or legacy `<!-- cad-diff -->`) PR comment.
