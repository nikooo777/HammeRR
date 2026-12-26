[← Manual](README.md)

# Generated reflections

Capture scene cubemaps and pack them into the published BSP.

> [!NOTE]
> Native capture requires Linux and a signed-in Steam client.
> Use the CS:S engine, texture compiler and BSP packer from the same
> supported build. HammeRR accepts Linux build 27426680. If a file does
> not match, verify the game files in Steam.

## Generate reflections

1. Place `env_cubemap` near reflective surfaces.
2. Set **Position** and **Advanced properties → Cubemap Size**.
3. Save the map.
4. Open **Build settings…**.
5. Choose **Direct LDR** or **Direct LDR + HDR**.
6. Enable **Generate reflections**. Set **Reflection bounces** to **1** through **4**.
7. Check that the capture runtime is ready.
8. Close settings, then click **Compile** or **Run map**.
9. Follow the sample visits in **Build results…**.

Keep **1** for a single capture. Choose **2** to show a reflection inside
another reflection. Each extra bounce needs a rendered face bound to a
cubemap. It starts a new CS:S client per channel with the previous verified
cubemaps. **Indirect light** controls diffuse light separately.

The first bounce visits each sample once per channel. Each extra bounce
visits it twice, for warmup and capture. For example, two samples with
two bounces and both channels need 12 visits.

For a [compile region](compile-regions.md), include a clear Terrorist
spawn and lights. The private client joins this team before capture.
All patches of one cut terrain face use the same sample.

LDR builds capture LDR. Dual-channel builds capture LDR, then HDR.
HammeRR holds the requested exposure for each HDR pass, even if frame time changes.
The BSP is published only after all required captures and verification succeed.
For **Cubemap Size**, HammeRR captures **Default** at 128×128. You can set a size up to **256x256**.
256×256 capture also requires `wlr-randr`.

Captures include supported [final detail models, cards and shapes](material-detail-scattering.md#capture-details-in-reflections).
Their original assets must stay mounted; reflection generation does not pack them.
Capture also includes native physics and dynamic props, sprites and ropes.
Model companions, break models and material dependencies must resolve.
Physics files can use short names for break models and ragdolls.
The private client runs the authored scene through its normal startup and warmup;
physics, animation and map I/O stay active. Props keep their original classes.
The capture does not represent a later gameplay state.
Unused detail models and sprite atlases are not required.

## Preview a capture

1. After compilation, open **Build → Inspect compiled map → Baked surfaces…**.
2. Click **Prepare**, then **Show**.
3. Choose **Channel** and click **Apply lighting**.
4. Move the camera. Each reflective face uses its assigned sample from the BSP.

The preview uses the captured scene. Moving objects do not update the textures.
Use [Baked surfaces](baked-surfaces.md) for the supported materials.

## Configure the capture runtime

1. Click **Configure capture…** in build settings.
2. Set **CS:S folder**, or leave it empty for the verified mounted installation.
3. Set **Steam folder**, or leave it empty for the unique running client.
4. Click **Apply capture runtime**.
5. Check the resolved paths and readiness.

**Cancel runtime edit** discards pending paths. The client checks Steam sign-in
when capture starts. Configuration does not launch the game.
These machine paths stay outside build recipes.

## Reflective props

Materials with `$envmap env_cubemap` need scene samples for scene reflections.
A reflective-prop warning identifies eligible inspected materials when generation is disabled.
Sample records alone contain no captured textures.

## Face assignment

Empty **Brush faces** uses automatic assignment.
Use [Cubemap faces…](cubemap-faces.md) for supported manual bindings.
[Collapse references](instances.md#collapse-references-into-editable-geometry)
can make checked child samples and their direct world/detail bindings editable.
The same preparation preserves sample positions and sizes; manual bindings
follow the fresh authored side IDs. This conversion does not capture reflections.
Supported samples and ordinary world/detail bindings can also come from [referenced assemblies](instances.md).

## Native warnings

CS:S loads unused BSP material records too. It can warn about their original
`env_cubemap` values after generated surface bindings pass verification.
This warning alone does not identify an unbound drawn surface.

## Limits

- Fullbright cannot generate reflections.
- Steam, the supported CS:S runtime and the private capture dependencies must be available.
- Capture uses private clients with `-insecure` and `sv_lan 1`.
- Missing channels, unsupported capture scenes, failed verification or cleanup errors stop publication.
- Included model references, external animation files and local animation events stop capture.
- Authored scripts and console-command entities cannot run in private capture.
- Incomplete records and replaced or rewritten Cloud logs stop capture. Audit limits are 64 MiB total and 8 MiB added during capture.
- **Cancel build** waits for owned capture cleanup.
- Moving objects, animation and map events can change the scene between captures.
- Root-face binding inspection and drafts include assembled sample choices. Edit child faces and helpers in their source map.

<!-- page-nav -->

---

[← Compile regions](compile-regions.md) · [Manual](README.md) · [Cubemap faces →](cubemap-faces.md)
