[← Manual](README.md)

# Switchable lights

Let players turn lights off and on, with emergency lights that take over in the dark.

![The same room in CS:S with the main lights on, and with only the red emergency lights](images/switchable-lights.png)

Open `examples/de_blackout.vmf` from the project folder to see it in a complete bomb map.
A breaker in the middle turns off bomb site A and opens a shutter.

## Name the lights

1. Place the lights of the room. Select them all; hold <kbd>Ctrl</kbd> to add one.
2. Click **Rename…**. Type `main_lights` above the list and click **Same name**.
3. Click **Preview**, then **Apply renames**.
4. Place a few weaker lights in another color. Name them `emergency_lights` in the same way.
5. With those selected, click **Edit properties…** and turn on **Initially dark**.

Lights that share a name switch together and count as one group.

## Build the switch

1. Draw a brush for the switch and click **Tie to entity…**. Choose `func_button`.
2. Turn on **Don't move** and **Use Activates**. Set **Delay Before Reset (-1 stay)** to a few seconds.
3. Place a `logic_branch` next to it. Name it `power` and set **Initial value** to `1`.
4. Select the button and open **Connections…**. Add **OnPressed** → `power` → **ToggleTest**.
5. Select `power`, open **Connections…** and add these:

| When this fires | Send to | Run this input |
| --- | --- | --- |
| **OnTrue** | `main_lights` | **TurnOn** |
| **OnTrue** | `emergency_lights` | **TurnOff** |
| **OnFalse** | `main_lights` | **TurnOff** |
| **OnFalse** | `emergency_lights` | **TurnOn** |

6. Choose **Direct LDR** under **Build lighting**, compile and play.

Send more from the same two outputs, such as **Open** and **Close** for a door or
**PlaySound** for a noise. In CS:S everything returns to its start at the next round.

## Why not Toggle

It is tempting to send **Toggle** from the button to every light and door. Do not:
a door ignores **Toggle** while it moves, but lights never do. A few quick presses then
leave the door open with the lights on. With `logic_branch`, one entity remembers the
state and tells everything else exactly what to do.

## Limits

- A map can have up to 32 groups of named lights.
- One surface can receive up to three groups besides the ordinary light. When a build
  stops because of this, give neighboring rooms the same light name or move groups apart.
- Light of a named group bounces like other light, so it also reaches the next room
  through an open doorway.

<!-- page-nav -->

---

[← Entities and logic](entities.md) · [Manual](README.md) · [Bulk entity workflows →](bulk-entities.md)
