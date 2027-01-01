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
  Password fields omit their value from the accessibility tree.
- `common/combobox-base.slint`: per-row matching instead of experimental `index-of`.
  Arrow keys move a highlight in the open list and Enter takes it, so passing
  over an option does not apply it. The mouse wheel scrolls the panel and never
  changes the value, also in `common/spinbox-base.slint`.
- `fluent/combobox.slint`: the list is as wide as its longest text and taller.
- `fluent/scrollview.slint`, `textedit.slint`, `tableview.slint`: no `@deprecated`/`@shadowable`.
- `fluent/menu.slint`, `common/menus.slint`: theme colours, compact rows and an
  explicit font size. Slint opens menus without a parent window, so they would
  otherwise use the font size of the desktop.
- `common/menu-base.slint`: a cancelled press does not activate an entry. The
  editor sets `MenuPress` when it cancels one, so no other row takes the release.
- `common/slider-base.slint`: a cancelled drag calls `drag-cancelled` instead of
  releasing a value; whoever owns the value decides what to show then.
  `SliderDrag` asks the editor before the pointer or a key takes hold of a slider
  and before each step. Clearing it ends the drag without another value. Only the
  slider that was grabbed last may change. The key pressed last moves a slider, and
  the movement ends when no key is held any more.
- `common/spinbox-base.slint`: asks `SliderDrag.refuses-number` before each change,
  so nobody steps from a number that is not up to date. A held arrow key asks like
  a held slider and stops at the first refusal.
- `common/combobox-base.slint`: Up and Down on a closed list ask like a number box.
- `common/lineedit-base.slint`: fields for numbers ask `SliderDrag.refuses-text`
  before each key. The editor ignores it when a tool shows another draft by then, or
  when a window put another number into the field. `holds-number` makes a free text
  field ask too, for numbers such as `1e-3` that `InputType.decimal` does not take.
- `common/assistive-press.slint`: disabled and read-only controls ignore assistive
  technology, and the editor can refuse its presses and values like a click.
- Removed: tab widget, radio group, date and time pickers and
  `std-widgets.slint` (builtin-only elements or unused).
- Density: 26px control height and tighter padding in button, line edit,
  combo box, spin box and list items; 15px default button icons.

Re-copy and reapply these changes when upgrading Slint.
