# Spike A: libcosmic window, theme, opacity

- libcosmic rev `8fa46ccd444ca6521ce247ef62c63f9e207348e5` (2026-11-09) builds on Rust 1.100.1. Features: `winit, tokio, wayland, wgpu, a11y, multi-window, surface-message, dbus-config, xdg-portal`, `default-features = false`.
- Theme: `cosmic::theme::active().cosmic()` returns `cosmic_theme::Theme`. Read on this machine: `is_dark=true`, `accent_color()` = rgb(1.0, 0.3137, 0.0), `corner_radii.radius_m` = 16.0, `frosted_windows=true`.
- Transparency: `Settings::default()` has `transparent: true`; `theme.background(transparent=true).base.alpha` = 0.282 here (COSMIC's translucent window layer). Use `background(true)`/`primary(true)`/`secondary(true)` containers so alpha follows the user's setting. `AlphaMap` (`extremely_low` .. `very_high_2`) and `frosted*` flags are public fields on the theme.
- Live update: `src/app/cosmic.rs` subscribes to theme config changes and swaps the theme (and `transparent`) itself, so `view()` that reads `theme::active()` each frame follows COSMIC without restart.
- Shape morphing: iced redraws on a time subscription, so Pulse will drive its own spring animator and animate corner radius and size per frame. Path-level shape morphing is not attempted; radius and size animation only.
- Screenshots: `cosmic-screenshot --interactive=false -s DIR` captures the whole multi-monitor desktop. Do not use it casually (it captures other windows); verify UI by logging state and by window-scoped captures only.
