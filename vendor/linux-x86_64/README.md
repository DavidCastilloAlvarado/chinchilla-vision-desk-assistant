# Bundled XWayland keymap libraries

These are the unmodified runtime libraries from Ubuntu 26.04
(`libxkbcommon-x11-0` 1.13.1-1 and `libxcb-xkb1` 1.17.0-2ubuntu1). They are
embedded into the Linux x86-64 binary so the panel can use the X11 backend on
a Wayland desktop when XWayland is available.

The X11 backend is what lets a normal window ask EWMH for
`_NET_WM_STATE_ABOVE` (always on top). Native Wayland has no such request and
GNOME ignores it.

- `LICENSE.libxkbcommon-x11` — MIT license and package copyright.
- `LICENSE.libxcb-xkb` — MIT license and package copyright.

Opt out of the XWayland path at runtime with `CHINCHILLA_PIN=0`.
