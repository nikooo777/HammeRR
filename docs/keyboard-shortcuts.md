[← Manual](README.md)

# Keyboard shortcuts

Give each of 37 editor commands up to two shortcuts.

1. Choose **Edit → Preferences… → Keyboard shortcuts**.
2. Click a command. To find it, type its name or its keys in the search field.
3. Click **Press keys…** next to **Shortcut** or **Second**, then press the keys.
4. Click **Save shortcuts**.

**Remove** clears a shortcut. An orange shortcut in the list differs from the default.
If two commands use the same keys, a warning names them and saving stays off until you change one.

## Keys in a row and keys by position

Click **Details** for more choices:

1. Set **Kind** to **One combination** or **Two in a row**.
2. Set **Key by** to **Letter** or **Position**, then choose the **Key**.
3. Set **Ctrl**, **Shift**, **Alt** and **Meta** as required.

**Letter** follows your keyboard layout. **Position** uses the place of the key,
such as **KeyW**, whatever letter it types. The list shows the printed letter.
Changing **Key by** clears the key; choose it again.

For two combinations in a row, press the first, release it, then press the second
within one second. **Escape** cancels. A different second key, a click, typing in
a field or another dialog also cancels.

**Reload saved** discards your changes here and loads the saved shortcuts.
**Restore defaults** saves and uses the default shortcuts. **Close** discards
changes that you did not save.

## Commands

| Area | Commands |
| --- | --- |
| File and clipboard | New map, Open map, Save map, Save map as, Copy objects, Cut objects, Paste objects |
| Camera | Camera forward, Camera backward, Camera left, Camera right, Camera up, Camera down |
| Editing | Undo, Redo, Frame selection, Delete selection, Duplicate selection |
| Projection | Perspective, Top, Front, Side |
| Selection | Objects, Faces |
| Display | Asset panel, Show grid, Snap to grid, Tool textures, Selection outlines, Hide selected in editor, Show all editor-hidden |
| Transform | Select tool, Move handles, Rotate handles, Scale handles |
| Authoring | Draw brush, Clip mode |

The default file and clipboard shortcuts are <kbd>Ctrl</kbd>+<kbd>N</kbd>, <kbd>Ctrl</kbd>+<kbd>O</kbd>, <kbd>Ctrl</kbd>+<kbd>S</kbd>,
<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd>, <kbd>Ctrl</kbd>+<kbd>C</kbd>, <kbd>Ctrl</kbd>+<kbd>X</kbd> and <kbd>Ctrl</kbd>+<kbd>V</kbd>, respectively. They run
the same editor controls, including existing dialogs and review steps.
<kbd>Ctrl</kbd>+<kbd>B</kbd> shows and hides the asset panel. If you saved your own shortcuts
before this command was added, assign its key here.

The default camera shortcuts use the physical positions **KeyW**, **KeyS**, **KeyA**,
**KeyD**, **KeyE** and **KeyQ**, respectively. To switch a saved camera binding,
open **Details**, set **Key by** to **Position** and choose the key.
Camera directions allow single strokes only. Hold <kbd>Shift</kbd> to boost
movement speed. Release the original key to stop movement. **Frame selection**
uses the physical position **KeyF** by default.

**Undo** uses logical <kbd>Ctrl</kbd>+<kbd>Z</kbd> by default. To use the same key
position across layouts, choose **Position**, **KeyZ** and **Ctrl** under **Details** for
**Undo**. Click the viewport before undoing a map edit. In a text field,
<kbd>Ctrl</kbd>+<kbd>Z</kbd> and <kbd>Ctrl</kbd>+<kbd>Y</kbd> always belong to the text,
with or without <kbd>Shift</kbd> and whatever you assign them to. Other keys that you
set for **Undo** and **Redo** act on the map there too.

## Limits

- Text fields and focused controls keep native handling. Configured commands
  run after the focused control rejects the key. Buttons may consume Space or
  Enter; an unbound Tab moves focus. Pointing at the viewport gives it keyboard
  focus unless text is being edited. The desktop must deliver the combination.
- **Escape** stays reserved. In a text field of the main window it returns the keyboard to the view.
- The shortcuts for **New map**, **Open map**, **Save map** and **Save map as**
  also work while a text field of the main window has focus. Saving includes
  the text you just typed.
- A shortcut with two combinations in a row does not work in a text field.
  Press <kbd>Escape</kbd> first.
- Exact <kbd>Ctrl</kbd>+<kbd>K</kbd> opens command search, also while a
  text field has focus; modified
  alternatives such as <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>K</kbd> can be assigned.
- Arrow keys and **PageUp**/**PageDown**, with no modifier or only **Shift**,
  keep fixed nudging behavior. Include **Ctrl**, **Alt** or **Meta** to bind them.
- A single stroke cannot also be a sequence prefix. Conflicting logical and
  physical bindings reject when they could match the same key input.
- Projection, selection-mode, display, transform, authoring and editor-visibility
  commands start unbound. Older files retain their existing bindings and add
  the original file, clipboard and logical camera bindings for any missing fields.
- Hide requires selected objects and committed geometry. Show all restores only
  temporary editor-hidden objects, including during a preview.
- Changing Objects/Faces carries the selection over and clears drafts. Faces also stops
  brush drawing and clipping. Display toggles do not save grid or preview defaults.
- Invalid or changed storage requires **Reload saved** before another write,
  or **Restore defaults**. Failures preserve the current bindings
  and unsaved form values.
- Saving bindings does not edit the map. Executing a command has the same effect
  as its editor control.

<!-- page-nav -->

---

[← History](history.md) · [Manual](README.md) · [Navigation defaults →](navigation-defaults.md)
