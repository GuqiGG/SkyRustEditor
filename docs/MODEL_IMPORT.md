# User model import boundary

`web/model-import.mjs` exposes `await parseModelFiles(files, entryName?)` and `await decodeImportedImages(model)`. `files` accepts browser `File[]` or a `Map<string, Uint8Array>` for tests. A single selection must include the model and every MTL, image and buffer it references. Directory-relative paths are retained. No network requests are made. Binary glTF is recognized by GLB magic even when the filename ends in `.glf`; this does not imply a separate general GLF format.

The portable schema lives in `crates/sky-core/src/imported_model.rs`. Primitives retain original positions, complete normals, complete TEXCOORD_0 UVs, u32 triangle indices, per-primitive material indices, and the node world matrix (column-major). Missing normals produce flat triangles. Materials retain base color RGBA, metallic/roughness, emissive RGB, the three PBR image bindings, opacity mode and sidedness. Images retain original PNG/JPEG bytes. The browser optionally caches decoded width/height/RGBA8 for preview and native texture export. Encoded originals are never overwritten by decoded pixels.

Stable IDs are `model-` followed by a SHA-256 of the parsed geometry/material/image description. Optional preview pixels are excluded. Scene assets use `imported/<id>` and are inserted with `SceneEdits::add_imported_model`; repeated IDs reuse existing geometry, and collisions with differing geometry/materials/encoded images fail. `SceneEdits` V7 preserves models inline and validates references on import. IDs are content identity labels, not authenticity signatures.

## Supported subset

- OBJ: triangle faces, positive/negative indices, explicit normals or generated flat normals, one two-dimensional UV channel, multiple `usemtl` groups. OBJ UV V is converted to the glTF image convention. A smoothing group requires explicit exported normals.
- MTL: `Kd`, `Ke`, `Ns`, `Pr`, `Pm`, `map_Kd`, `map_Ke`, opaque `d`/`Tr`, zero ambient/specular, basic `illum`. Texture paths may contain spaces. Export triangles from the source application; quads and polygons are rejected rather than incorrectly triangulated.
- glTF 2.0 JSON with external/data-URI buffers, and GLB 2.0 with JSON/BIN chunks. Node hierarchy/TRS/matrices and multiple primitives are preserved. Accessor byte offsets/strides and normalized integer UV/normal data are checked. Unindexed triangles are supported.
- glTF metallic/roughness PBR: baseColor factor/texture, metallic/roughness factors/texture, emissive factor/texture; OPAQUE and double-sided materials. MR texture G is roughness, B is metallic. BaseColor/emissive color interpretation is the renderer/exporter's responsibility; MR is linear. Images use repeat wrapping, linear magnification, trilinear mipmapped minification. Nonmatching explicit sampler settings fail.
- PNG/JPEG encoded images; browser preview currently requires 8-bit PNG. Image color profiles are removed only from a temporary preview copy because glTF ignores them. ImageBitmap disables orientation, premultiplication and color conversion; a WebGL2 RGBA8 attachment returns decoded byte channels without a shaded pass or Canvas2D color/premultiplication path.

Unsupported semantics fail explicitly: glTF extensions (including required extensions, Draco/meshopt and texture transforms), animation, skinning, morphs, normal/occlusion maps, vertex colors, tangents, additional UV sets, non-triangle modes, sparse accessors, alpha blend/mask, cameras, unsupported MTL properties/options, missing dependencies, malformed buffers/indices/matrices and nonfinite values. Static import deliberately does not discard these properties silently.

## Limits and persistence

The parser input budget is 64 MiB, at most 1,000,000 final vertices total, 4,096 primitives/materials and 1,024 images. Model/scene validation limits original image bytes and decoded RGBA bytes to 64 MiB each; decoded images are at most 8,192 pixels per side. Matrices must be finite, affine and nonsingular; normals cannot be zero.

The current application scene/project and desktop patch message limit is **2 MiB serialized JSON**, much smaller than the parser input ceiling. The UI must decode and add to a cloned scene, estimate the full serialized scene size, and reject before commit if it exceeds that limit. This keeps the prior project intact. This iteration does not move binary resources to IndexedDB or increase native export limits.

## Checks

`node scripts/test_model_import.mjs` covers OBJ/MTL/multi-material/PNG preservation, glTF PBR/node transforms, GLB bytes with `.glf` filename, stable IDs and malformed/unsupported rejection. `node scripts/test_model_import_browser.mjs` uses an existing Chrome CDP endpoint (default port 19227), creates and closes its own test tab, and checks exact 2x2 PNG byte channels, row orientation, original image preservation and unchanged ID. Rust unit tests cover schema geometry validation, decoded image dimensions, model deduplication/collision rejection and scene reference persistence. Cargo/build checks are coordinated by the root agent.
