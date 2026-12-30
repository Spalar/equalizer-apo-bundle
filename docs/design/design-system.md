# EQ APO design system

Screens use `docs/design/tokens.json`. This file states the rules those tokens serve.

## Emotion, accent, type, voice

The product aims for **assured**: the person can see whether audio is processed and what the curve is doing.

The accent hue is **192** (teal). It reads as a live audio signal and stays distinct from Windows blue, error red, and warning amber. Solid fills use step 9. Text on the light solid is white. Text on the dark solid is the dark page colour.

The typeface is **Segoe UI**, with the system fallback stack. Weights are 400, 500, and 600. Case is sentence case. Body line height is 1.5. Text blocks stay at most 65 characters wide.

Voice is calm and direct. Labels are one to four words. State is named in words as well as colour. An error says what happened and what to do next. No exclamation marks in errors. Every string can be translated.

## Colour

Neutral layers: page, surface, raised, separator, ink, soft ink. One teal accent as a 12-step scale. Semantic colours are for meaning only: info, success, warning, error. Dialog overlays use `scrim`, a dark translucent black that stays dark in both schemes and is never mixed from `ink`.

Hairline separators divide groups. Control edges use `border`, which meets 3:1 against page and raised. Focus uses a 2 px accent ring with 2 px offset.

Light and dark pairs are both in the tokens. Do not invent a third theme.

## Space, type, layout

Spacing uses the 4 px grid only: 4, 8, 12, 16, 24, 32, 48, 64. Page padding 24. Sections 32. Inside a group 16. Small gaps 8. Touch targets at least 44 px.

Radius: small 4, medium 8, large 12. Separation is hairline. No card inside a card.

Phone first. Fluid until 640 px and 1024 px. Nothing important is hidden on a narrow window. One main action per view.

Top-level app navigation is strictly two tabs: Equalizer, and Devices & Setup.

## States and motion

Every control has default, hover, pressed, focus, disabled, and loading. Hover is a tint. No state change moves the layout. Animate only transform and opacity.

Control motion is 70–120 ms. Small changes are 150–300 ms. Nothing lasts more than 500 ms. Entry uses ease out.

When `prefers-reduced-motion: reduce` is set, every duration token is `0ms`, and animation and transition are `none`.

## Access

Everything works from the keyboard in a logical order. Headings stay in order. Every field has a visible label. Meaningful pictures have alt text. Meaning never depends on colour alone.

Live status uses `aria-live="polite"` for progress and `aria-live="assertive"` for rollback and hard errors.

## Keyboard

| Shortcut | Action |
| --- | --- |
| Tab / Shift+Tab | Move through controls |
| Ctrl+1 | Equalizer tab |
| Ctrl+2 | Devices & Setup tab |
| Ctrl+B | Toggle bypass |
| Ctrl+Shift+W | Open Auto Wizard |
| Escape | Close Auto Wizard or tray popover; wizard Escape is Cancel and rolls back |
| Enter / Space | Activate the focused control |

## Components

- **Button**: one primary per view. Solid or ghost. Loading keeps the label width and shows a busy state.
- **Tabs**: two tabs only. Current tab uses `aria-selected`.
- **Field**: label above the control. Error text sits beside the field.
- **Checkbox**: 44 px hit area. Label is the accessible name.
- **Curve**: the live frequency response is the strongest element on Equalizer.
- **Dialog**: Auto Wizard traps focus. Tray is a flyout, not a dialog.
- **Banner**: rollback and failure stay in view until dismissed or resolved.
- **Empty**: says what is empty and one next step.
