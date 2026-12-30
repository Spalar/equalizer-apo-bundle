# Screen specifications

Functional source: reference `5bee88f9-cecb-424d-8f0a-f29b138c06e2` (Configurator: Playback/Capture, device table, Pre-mix/Post-mix, APO mode) and `3ad20b1c-ec57-4064-b4f8-12fe496b4b86` (Configuration Editor: preamp, Graphic EQ 15/31/variable, live curve, Allow silent buffer modification).

The app answers one question per view. Equalizer: what does this device sound like now. Devices & Setup: is processing installed on this device. Auto Wizard: did you hear the EQ. Installer: is the bundle installed.

Top-level navigation is strictly two tabs: **Equalizer** and **Devices & Setup**. Auto Wizard, tray, and `/installer` are not tabs.

## Flow

1. `/installer` shows highlights and one Install action.
2. Progress reports real stages. Failure stays on the installer with the next step.
3. Success offers **Launch App & Auto Wizard**.
4. Auto Wizard pins the selected playback device, tries LFX/GFX, then SFX/EFX, then SFX/MFX, restarts Windows Audio, then plays bypass then EQ.
5. Yes saves. No tries the next mode. Cancel restores the pre-wizard state and shows a rollback alert.
6. Daily use is Equalizer, or the tray popover for bypass.

Empty, loading, and error paths are specified on each screen. A wait over a few seconds names the work and can be cancelled where the action allows it.

## Shared chrome

Window title: EQ APO. Status line under the tabs names processing: `Processing on`, `Bypassed`, or `Not installed`.

ARIA: `banner` for the title row, `navigation` for the two tabs, `main` for the tab panel. Tabs use `role="tablist"`, `role="tab"`, `role="tabpanel"`. Only two tabs exist.

Keyboard: Ctrl+1 Equalizer, Ctrl+2 Devices & Setup, Ctrl+B bypass, Ctrl+Shift+W Auto Wizard, Escape closes overlays.

Loading: skeleton holds the curve and list space. No spinner under 300 ms.

## Equalizer

Question: what does this device sound like now.

First seen: live frequency response curve, then bypass and preamp, then Graphic EQ.

Contents, from `3ad20b1c-ec57-4064-b4f8-12fe496b4b86`:

- Device selector (same list as Devices & Setup).
- Master on / bypass. Label: `Equalizer on` or `Bypassed`.
- Preamp, in dB, with a numeric field and slider.
- Graphic EQ mode: `15-band`, `31-band`, `variable`.
- Band gains. Variable mode allows at most 64 bands.
- Presets. Preset name at most 64 characters.
- Live frequency response curve. Text alternative lists peak gain and the current mode.
- Instant apply writes `config.txt`. Status: `Saved` or the write error.

Main action: none extra while editing; bypass is the frequent action. Preset apply is secondary.

Empty: `No playback device is available. Connect a device, then open Devices & Setup.` Action: open Devices & Setup.

Error: `The equalizer could not be saved. Audio is unchanged. Try again.`

Long text: device names wrap; the curve stays visible.

Narrow: curve on top, bands scroll horizontally, preamp stays above the fold.

ARIA: curve `img` with a text summary. Bypass is a switch with `aria-checked`. Band sliders have names such as `1000 Hz`.

## Devices & Setup

Question: is processing installed on this device.

First seen: selected device and install status, then Apply.

Playback and Capture lists, from `5bee88f9-cecb-424d-8f0a-f29b138c06e2`. Columns: Connector, Device, Status. Status examples: `APO can be installed`, `Default device, APO will be installed`, `Installed`, `Not installed`.

APO mode, all three required:

- Install as LFX/GFX
- Install as SFX/MFX
- Install as SFX/EFX

Troubleshooting, all five required, behind one fold labelled `Troubleshooting`:

- Pre-mix: Install APO
- Pre-mix: Use original APO
- Post-mix: Install APO
- Post-mix: Use original APO
- Allow silent buffer modification

Also: attach or detach, Restart Windows Audio (no PC reboot), Copy device command, Start Auto Wizard.

Main action: **Apply to device**. Restart is secondary and names the wait: `Restarting Windows Audio`.

Empty: `No audio devices found. Connect a playback or capture device, then refresh.`

Loading: device rows keep their height.

Error examples:

- UAC cancelled: `Windows permission was cancelled. Device settings were restored. Try Apply again and accept the prompt.`
- Audio lock: `Windows Audio did not restart. Settings were restored. Close apps that use audio, then try Restart Windows Audio.`
- Endpoint removed: `The selected device was removed. Choose another device.`

ARIA: device table `grid` or list with row names. Mode is a labelled `listbox` or radio group. Checkboxes keep the screenshot labels. Restart status is `aria-live="polite"`.

Keyboard: arrow keys move the device list. Apply is reachable after the troubleshooting fold.

## Auto Wizard

Modal dialog. Title: **Auto Wizard**. Focus is trapped. Escape and Cancel roll back.

Steps:

1. Confirm the playback device. The wizard pins that endpoint id. No default fallback.
2. Apply the current mode, restart Windows Audio, play bypass, then EQ.
3. Ask: `Did you hear the equalizer?`
4. **Yes** saves. **No** tries the next mode. **Cancel** restores the snapshot.

Mode order: LFX/GFX, then SFX/EFX, then SFX/MFX.

A/B: two labelled plays, `Play original` and `Play equalizer`, on the pinned device. Yes stays disabled if the route fails.

Rollback alert, assertive: `Setup did not finish. Previous audio settings were restored.` Then the cause: all modes failed, UAC cancel, audio lock, or device removed.

If every mode fails: `No install mode produced a working equalizer. Previous settings were restored. Open Devices & Setup to try a mode yourself.`

ARIA: `role="dialog"` `aria-modal="true"` `aria-labelledby` the title. Step text is `aria-live="polite"`. Rollback is `aria-live="assertive"`.

## Tray popover

Flyout, not a third tab. Contents:

- Status: Processing on, Bypassed, or Not installed
- Bypass
- Open
- Launch at startup (opt-in)
- Exit

Main action: Bypass. Open shows the 2-tab window. The popover does not add tabs.

Keyboard: first focus is Bypass. Escape closes. Screen reader name: `EQ APO tray`.

## Installer `/installer`

Adobe-style showcase. One window. Product name and version first.

Highlights:

- System-wide equalizer
- Restarts Windows Audio without a PC reboot
- Guided Auto Wizard

GPL-2.0 notice: Equalizer APO is a separate GPL-2.0 program. This installer runs the unmodified Equalizer APO 1.4.2 setup with `/S`. The app itself is MIT.

If Equalizer APO is already present, the installer says so and continues. There is no skip switch.

Main action: **Install**. Progress names the stage: checking the package, installing Equalizer APO, installing EQ APO, finishing.

Success: **Launch App & Auto Wizard**.

Errors:

- Hash mismatch: `The Equalizer APO package did not match the expected checksum. Nothing was installed.`
- Installer failure: `Installation stopped. Windows was not changed by this step. Try Install again.`

Narrow: highlights stack. Install stays visible.

ARIA: progress `role="progressbar"` with a text stage. GPL notice is visible text, not an image.

## States every screen must show

Default, hover, pressed, focus, disabled, loading. Reduced motion sets duration to 0 ms. Light and dark both use the tokens. Contrast stays at least 4.5:1 for text.
