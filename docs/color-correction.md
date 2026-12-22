[← Manual](README.md)

# Color correction

Preview one Source color lookup table (LUT) across the complete editor viewport.

1. Open **View → Previews → Color correction…**.
2. Click **Browse…** and choose a `.raw` color table. To use a path, enter it and click **Load**.
   The view changes at once.
3. Drag **Weight** to blend between the original colors and the full correction.
4. Turn **Show color correction** off and on to compare.

![The chapel hill in its own colors on the left and through a warm color table on the right](images/color-correction-comparison.png)

**Remove color table** turns the preview off and forgets the table.
**Close** only closes the window. The colors stay in the view.

## Limits

- The preview starts off. Settings are temporary. They do not change the VMF, undo history or compiled map.
- Use exactly 98,304 bytes: 32 × 32 × 32 RGB8 entries, red index fastest, then green, then blue. Headered images, `.cube` files and other sizes are unsupported. A raw file cannot identify incorrect channel order.
- Correction applies to display colors across the complete viewport, including the background, grid and selection. Native HDR, tone mapping, LUT entities, volumes, transitions and multiple LUTs are unavailable.
- Missing or changed input invalidates the LUT. Load it again. A failed load clears earlier data.
- Corrected views are limited to 4096 pixels per axis and 64 MiB of additional
  target storage. A GPU or size error in Legacy display shows an ungraded
  desktop frame with an error. An active HDR pane refuses the affected frame;
  `render_view` fails in either mode.

<!-- page-nav -->

---

[← Fog preview](fog.md) · [Manual](README.md) · [Reference images →](reference-images.md)
