[← Manual](README.md)

# History

Inspect user, agent and system edits. Return to an earlier state through Undo/Redo.

1. Click **History…** beside **Undo** and **Redo**.
2. Use **Previous** or **Next** to find a step.
3. Select the step.
4. Check how many steps will be undone or redone.
5. Click **Go to this step**.

The target is the state immediately after that transaction.
**Go to the start…** selects the state before the first edit.
**Clear choice** clears the target.
**Refresh** reloads the list.

When you undo or redo to the saved state, the map no longer counts as changed.

## Limits

- History and navigation snapshots belong to one open document. They are not saved in the VMF.
- Navigation supports 256 transactions per jump.
- Apply or cancel active drafts before navigating.
- Changed source state requires a new selection.
- Navigation does not move the camera or save the file.
- A new edit replaces the available Redo branch.

<!-- page-nav -->

---

[← Portable VMFs](portable-maps.md) · [Manual](README.md) · [Keyboard shortcuts →](keyboard-shortcuts.md)
