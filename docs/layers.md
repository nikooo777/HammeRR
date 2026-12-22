[← Manual](README.md)

# Layers

Organize whole brushes and entities into named layers.

## Create or edit a layer

1. Select the objects.
2. Open **Layers…**.
3. Click **New layer**.
4. Enter a **Name**.
5. Choose the **Color**. To nest the layer, choose its parent under **Inside**.
6. Review the **Members**.
7. Click **Preview changes**.
8. Click **Apply changes**.

**Use map selection** replaces the members. **Add map selection** and **Remove map selection** change them.
Choose an existing layer, then **Edit layer** to revise it.
Cancel discards pending changes.

## Select, hide or delete

1. Find the layer in **Find a layer by name or ID**.
2. Set **Include child layers** as required.
3. Use **Select members**, **Hide** or **Show**.

**Delete layer…** removes the layer after review. It keeps the member objects.
Layer visibility is saved in the map.

> [!WARNING]
> Hidden members are left out of compiled builds. Show them before you compile.
[Temporary editor visibility](selection.md#temporary-editor-visibility) is separate.

## Automatic categories and saved rules

Use [Working region](working-region.md) for automatic object-type, exact
entity-class and loaded FGD group categories, custom exclusions, and map-local
rule profiles.

1. Open **View → Working region…**.
2. Choose **Categories**, find a category, then click its eye.
   This affects editor display and picking immediately.
3. Choose **Saved profiles** to save the applied filter and hidden
   categories with **Save as new**.
4. Use **Show everything** to restore otherwise-visible objects.

Categories follow authored map content; they do not change named-layer
membership. Saved profiles store rules, not copies of member objects.
Profile metadata is saved in the map; applying it does not change compilation
or saved hidden state.

FGD categories show **FGD · Parent / Name**, their exact-class count, current
whole-owner count and declaration source. One group adds one exclusion, even
when it contains many classes. Empty or unavailable declarations have disabled
category buttons; you can still remove existing rules under **Hidden now**.
FGD groups do not create or edit named layers, and they do not expand class
inheritance or wildcard patterns.

## Limits

- 2048 layers, 64 nesting levels and 32768 distinct memberships.
- Colors identify layer records; they do not recolor geometry.
- Layers contain whole objects, not individual faces or components.
- Imported unsupported layer/group links block authoring and remain preserved.

<!-- page-nav -->

---

[← Groups](groups.md) · [Manual](README.md) · [Map checks, notes and recovery →](map-tools.md)
