# Keyboard and mouse

The title reads a gamepad. While its window has focus, the keyboard and the mouse drive one
stand-in pad (`crates/victory-hle/src/modules/gameinput.rs`), merged with any real pad connected,
so both can be used at once. What each pad button does is the title's: the "action" column is
what it does in a game of this kind, and can differ.

## On foot

| Key | Pad | Action |
|-----|-----|--------|
| W A S D | left stick | move |
| Left Alt + W A S D | left stick half way | walk |
| mouse | right stick | camera |
| I J K L | right stick | camera (keys) |
| left mouse button | right trigger | shoot, attack |
| right mouse button | left trigger | aim |
| Z | left trigger | aim (without the mouse) |
| Shift | left stick click | run; again to sprint (the game's own prompt) |
| Space | X | jump |
| F | Y | enter or leave a vehicle |
| R | B | reload, melee; back in menus |
| Q, Tab, mouse back button | left shoulder | weapon wheel |
| E, mouse forward button | right shoulder | cover |
| Ctrl | A | whatever the game does with A (shown in its prompts) |
| C, H, middle mouse button | right stick click | look behind |
| V | View | camera mode, map |
| Esc | Menu | pause |
| arrows | D-pad | phone, radio, quick actions |
| T | D-pad up | phone |
| Enter, Backspace | A, B | confirm, back |
| X, Y | X, Y | the pad's buttons of those names |

## Driving

**G** turns the driving keys on, and again off; **F** (out of the vehicle) turns them off too. The
log says `driving keys`. While they are on, W does not walk: if W stops walking, press G. (Not Caps
Lock, which switches the keyboard's language on many desktops.)

| Key | Pad | Action |
|-----|-----|--------|
| W | right trigger | gas |
| S | left trigger | brake, reverse |
| A D | left stick | steer |
| Space | right shoulder | handbrake |
| mouse | right stick | camera |
| left and right mouse buttons | triggers | gas and brake too |

All the other keys are as on foot.

## Letters on other layouts

Letter keys count by where they are, not by what the layout prints on them. The letters above are
where a US keyboard has them, so on AZERTY W A S D are the keys marked Z Q S D.

## Settings

The F1 menu's MOUSE LOOK turns the mouse off and on (on unless `VICTORY_MOUSE_CAPTURE=0`; applied at
the next start). With it on, the pointer is hidden and kept in the window. Alt+Tab, or another window
taking focus, lets it go.

Environment variables, read at the start (`scripts/linux/play.sh ... -- --set NAME=value`):

| Variable | Default | Meaning |
|----------|---------|---------|
| `VICTORY_MOUSE_SPEED` | 1000 | mouse speed, in the mouse's counts a second, that pushes the stick all the way; lower is more sensitive |
| `VICTORY_MOUSE_DEADZONE` | 0.35 | the least push a mouse that moves at all gives the stick (1 is all the way, as with I/J/K/L); raise it if slow motion turns the camera too little, lower it if it jumps when you begin to move |
| `VICTORY_MOUSE_CURVE` | 0.5 | the power the mouse's speed is raised to before it is the stick's push; higher makes slow motion slower and fast motion no faster |
| `VICTORY_MOUSE_INVERT` | off | `1`: up and down swapped |
| `VICTORY_MOUSE_WARP` | on | `0`: the pointer is not put back in the middle of the window when it nears an edge, so the camera stops there |
| `VICTORY_ONE_PAD` | on | `0`: a real pad is a device of its own, and the keyboard drives a pad only while none is connected |
| `VICTORY_TITLE_KEYS` | off | `1`: the title also sees the keyboard as a keyboard. It reads one, and with the keys driving the pad too, W now and then did not walk |

The mouse is read by its raw input, as a PC game reads it (the pointer's position, the way before,
stood still under Wine with the pointer hidden and held in the window). The log says `the mouse is
read by its raw input` once it is. The title reads no mouse, only the pad (and a keyboard, which it
is not shown). So the mouse turns the camera through the stick, as I/J/K/L do: while it moves, the
stick is held, harder the faster it moves (its speed over the last 120 ms: the motion comes once a
frame), and let go a moment after it stops. It does not turn the camera by a fixed angle per inch the
way a PC game does: the title has a top turning speed, and gathers speed while the stick is held.
Every 5 s that the mouse moved, the log says how much and in how many polls it pushed the stick.
