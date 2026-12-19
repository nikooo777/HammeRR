[← Manual](README.md)

# Sounds

Find a sound, listen to a short preview, and assign it to an entity.

1. Place `ambient_generic`, or select entities with a common writable sound field.
2. Click **Browse…** beside **Sound Name**, or open **Entity → Choose sounds…**.
   If several fields are available, choose the **Sound field**.
3. Search by filename, folder or sound-script name.
4. Select a result. For scripts, choose an **Audition variant**.
5. Set **Preview volume**, then click **Play**.
6. Click **Stop** to stop playback.
7. Click **Use sound** to assign it to every captured entity in one Undo step,
   or **Cancel** to discard the choice.

The browser lists captured source values. Mixed values do not choose an asset.
Changing **Sound field** clears the pending choice.

Nothing plays automatically. Preview volume does not change the entity's game volume.
Use **Reload sounds** after changing files or scripts, then reopen the browser.

## Set a soundscape

1. Place `env_soundscape` or `env_soundscape_triggerable`.
2. In **Advanced properties**, set **Soundscape** to a script name such as
   `militia.CTSpawn`. Use the name inside the script.
3. Use **Check map… → Run checks** to find missing names or waves.

CS:S reads the files in `scripts/soundscapes_manifest.txt` and the optional
`scripts/soundscapes_<map>.txt`. Save the map first to use its own script.
Check the mix and triggers in CS:S.

## Limits

- Capture up to 64 whole entities with one common writable FGD sound field.
- Choose and Apply check the selected wave bytes and origin, plus the captured manifest/script sources for script choices. Changed data refuses; inspect again or use **Reload sounds** and reopen.
- Playback requires FFmpeg and ffplay. Browsing and assignment work without them.
- Previews cover at most ten seconds. Source files are limited to 16 MiB.
- The preview uses one wave without game mixing, attenuation, DSP, random selection or looping.
- The game chooses its own sound-script variant.
- Soundscapes, sentences, gender placeholders and map-specific script overrides are unsupported.
- Ambiguous scripts reject. Malformed scripts show warnings; catalog read failures show an unavailable state.
- A `wave` value must be text. A `rndwave` value must be a block of wave entries.
- Playback observation errors show a failed state with the error. **Stop** remains available.

<!-- page-nav -->

---

[← Material source](material-source.md) · [Manual](README.md) · [Entities and logic →](entities.md)
