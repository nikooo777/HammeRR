# Vendored Slint widgets

`fluent/` and `common/` are copies of the Slint 1.18.1 fluent style widgets
(`i-slint-compiler-1.18.1/widgets`), used as an ordinary widget library through
`../widgets.slint`. The compiler also takes menus, context menus and tooltips
from here: the UI build scripts put `fluent/` on the include path, which the
compiler searches before its builtin style. This needs the experimental flag
in `.cargo/config.toml`. Upstream licence headers are retained.

HammeRR changes, all required because user code cannot use compiler internals:

- `fluent/styling.slint`: palette colours come from `../../theme.slint`; dark only.
- `fluent/color-scheme.slint`: fixed dark scheme instead of `SlintInternal`.
- `fluent/lineedit.slint`, `common/lineedit-base.slint`: explicit property
  forwarding instead of the experimental `interface`/`implement` feature.
- `common/combobox-base.slint`: per-row matching instead of experimental `index-of`.
  Arrow keys move a highlight in the open list and Enter takes it, so passing
  over an option does not apply it.
- `fluent/combobox.slint`: the list is as wide as its longest text and taller.
- `fluent/scrollview.slint`, `textedit.slint`, `tableview.slint`: no `@deprecated`/`@shadowable`.
- `fluent/menu.slint`, `common/menus.slint`: theme colours, compact rows and an
  explicit font size. Slint opens menus without a parent window, so they would
  otherwise use the font size of the desktop.
- Removed: tab widget, radio group, date and time pickers and
  `std-widgets.slint` (builtin-only elements or unused).
- Density: 26px control height and tighter padding in button, line edit,
  combo box, spin box and list items; 15px default button icons.

Re-copy and reapply these changes when upgrading Slint.
