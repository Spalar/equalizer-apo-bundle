# EQ APO Application

A modern Windows wrapper for Equalizer APO. One installer bundles the unmodified Equalizer APO engine (`/S`) with a 2-tab tray app that can restart Windows Audio without a reboot and guide setup with a live-audio Auto Wizard.

The app keeps a 2-tab layout (Equalizer, Devices & Setup), a system tray, and QoL features such as automatic driver restart, a single install bundle, and settings.

## License

This application's source is MIT licensed. See [LICENSE](LICENSE).

Equalizer APO is a separate GPL-2.0 project. This repository does not link Equalizer APO as a library or copy its source. Packaging bundles the official unmodified Equalizer APO installer, verifies it with SHA-256, invokes it silently, and includes GPL-2.0 attribution.
