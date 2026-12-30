# Panel

Layer-shell panel for Niri on Wayland. Start `panel` from the session and run `panel settings` for device settings. Requires a Wayland session, Niri IPC, Vulkan, ALSA, DejaVu Sans, DejaVu Sans Mono and Noto Sans SC.

The accepted system provides `audio`, `power` and the socket-activated `panel-control` broker. Cargo installs only the unprivileged user interface. The broker protocol is retained in `protocol.rs`.

Install from a Wayland desktop user account on M19 or another compatible Linux system.

```sh
cargo install --locked --git https://github.com/dsoyet/panel
```

For a reproducible install, append `--rev` and the full commit ID. Use `cargo uninstall panel` to remove the executable.

The [original m15 source and history](https://github.com/dsoyet/buildroot/tree/860d866c5193a4c727a87fb5920d727f84b9f380/external/m15) remain available. Imported commits retain their source references. Third-party components retain their own licenses.

The lockfile pins [wgpu-hal](https://github.com/dsoyet/wgpu-hal) with the original Wayland Vulkan surface patch.
