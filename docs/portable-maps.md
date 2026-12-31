[← Manual](README.md)

# Portable VMFs

Keep a map and its custom assets in one `.vmf`. Open mounts the assets before
configured content. The recipient still needs the required base game.

![Custom brick walls restored from a portable VMF](images/portable-map-assets.png)

## Attach assets

1. Open a map. Select **File → Portable map…**.
2. Leave **Operation** at **Attach assets to current map**.
3. If needed, enter or **Browse…** for an explicit **Companion BSP**. Its complete
   PAK is imported.
   HammeRR never chooses a BSP from the VMF name.
4. Under **Content folders**, select **Add folder…** or enter asset roots, one
   full path per line.
   Each root contains folders such as `materials` and `models`. The first root wins.
5. Select **Attach assets**, then use **File → Save**.

HammeRR follows material includes, crack and fallback materials, textures,
sky faces, model files and materials, rope materials, sound cues and files,
color lookup tables and the declared material-emission file.
It also follows break models and ragdolls in physics files, including
names without `models/` or `.mdl`.
Model materials are searched in the directories listed by the model, in order.
An empty entry searches the root of `materials/`.

For models on runtime entities, HammeRR reads all local sequences.
It follows sound files, cues, footstep variants and particle effects.
Static props and detail props do not play these events.
An unknown event or unresolved cue stops sharing.

It keeps surface registries, their sound cues and all waves in custom
preloaded sound scripts. A saved map can override global cues with
`maps/<map>_level_sounds.txt`. HammeRR includes that script and all its
declared waves. A missing wave stops sharing even if the global cue works.
For [soundscapes](sounds.md#set-a-soundscape), it follows nested names,
loops and random waves. A renamed copy or BSP gets its level sound and
soundscape scripts under the new name. If a different script uses that
name, choose another name. Renaming still applies after you remove the last
soundscape entity.

For [particles](particles.md#use-a-map-particle-manifest), it keeps active
manifests, PCFs and the materials for referenced and preloaded effects.
If you remove the last particle entity, the retained PCF must still be in
an active manifest.
For smoke stacks, it includes each numbered material up to the first gap.
For water, it follows the bottom material, underwater overlay and named reflections.
Named cubemaps include the LDR texture and any matching `.hdr.vtf` file.
Water and slime require both textures.
For brush details, it includes the effective dictionary and all models for the
referenced types. Sprite details also include the sprite material.

Assets that match official installed game VPKs stay base-game dependencies.
If a VPK file fails its checksum, sharing stops. Restore the matching
archive parts before you try again.
Explicitly imported BSP assets are retained, including unused files.

Use the `.mdl`, `.vvd` and `.dx90.vtx` from the same model build.
Sharing stops if their model checksums differ or a vertex stream is truncated.
HammeRR checks mesh tables at every level of detail in the VTX files it reads.
With this set, older VMFs can open without the game's `.dx80.vtx` and
`.sw.vtx` files. Packaged files stay in the VMF.

On refresh, HammeRR searches the chosen folders, chosen BSP, retained
package and configured content in that order. Two names that differ only
in case in the selected folder stop sharing. Lower-priority copies do
not affect the selected file.

In the editor, Save and Compile refresh the dependencies. HammeRR reuses unchanged
compressed data. A failed refresh leaves the previous file intact.
The [standalone compiler](compile-and-play.md) checks the same dependencies
against the saved package. Supply `--fgd` for game-specific asset fields.

If a cached file changes or disappears, HammeRR stops reading that asset.
Select **File → Content refresh… → Reload content** to restore the files
from the open map. Save and Compile also rebuild a stale cache.

Use a different build path from the attached BSP. This applies to all open
documents. To build with the original name, save the portable VMF and reopen
it without the import paths. An alternate BSP name changes only the build's
map scripts. The open map keeps its own scripts. A map script cannot replace
a global script. For example, if you use a local soundscape file, do not
name the new map `manifest`.

Attach changes the content attachment. Geometry Undo retains attached assets.
Selected import paths belong to the current session. The VMF carries asset bytes,
not paths to the sender's computer. Reopen uses the retained package.

## Send a copy

1. Select **File → Portable map…**.
2. Set **Operation** to **Save portable VMF copy**.
3. Leave **Source VMF** blank to use the open map, or enter or **Browse…** for a
   source VMF.
4. Enter or **Browse…** for a different `.vmf` path in **Destination**.
5. Choose import sources if needed. Select **Save portable copy**.

The source and open document stay unchanged. Normal **Open** and **Save** need
no package switches. A package error refuses the operation.

## Use Hammer or an external compiler

1. Set **Operation** to **Export plain VMF**. Enter a different `.vmf`
   **Destination**, then select **Export**.
2. Set **Operation** to **Export assets ZIP**. Enter a `.zip` **Destination**,
   then select **Export**.
3. Extract the ZIP into a content root used by the external tool.
4. Open or compile the plain VMF with that root mounted.

These exports use the current map and its stored assets. They still work
if you move the imported BSP. To refresh the assets first, attach the BSP
at its new path. Keep export paths separate from open maps and attached BSPs,
including links to these files.

The portable file is VMF text with a versioned `hammerr_assets` root block.
Hammer and external compilers do not mount this block. Some readers skip unknown
blocks; others can reject them or discard them on save. Payload retention through
Hammer is not supported. Use the plain export for external editing or builds.

## Limits

- Version 1 uses a SHA-256 checked, DEFLATE-compressed ZIP with base64 chunks.
  Open validates paths, ZIP checksums, counts and sizes before extraction.
- At most 4096 custom files, 16 MiB per file, 64 MiB decoded data and 64 MiB ZIP
  data. A VMF is limited to 160 MiB. Up to 32 import folders are accepted.
- Each entity model can have up to 4096 local sequences and 4096 events in total.
- Portable paths use lowercase printable ASCII, including spaces. Windows
  forbidden characters, trailing dots/spaces, reserved names, unsafe paths and
  case collisions refuse the package. Content lives under `materials`, `models`,
  `sound`, `scripts`, `particles`, `resource` or `maps`. Root `.vbsp` and `.rad`
  files and `particles.txt` are also accepted.
- External VMF instances, external model animation/includes, unlisted PCFs,
  choreography, resource files, dynamic scripts, ambiguous sound cues
  and sound-script include/base directives, dynamic `$gender` sound paths,
  VTX LOD material replacements and unsupported dynamic material dependencies
  refuse sharing explicitly.
- Load definitions for map entities. The built-in `prop_detail_sprite` needs no FGD entry.
- Opening a portable VMF does not repair invalid map geometry or model data.
  Included bytes do not guarantee that the editor supports every rendering effect.
- Assets use a private local cache. Installed game files are never changed.
  No base-game redistribution rights are implied.

<!-- page-nav -->

---

[← Open documents](open-documents.md) · [Manual](README.md) · [History →](history.md)
