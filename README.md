# TailscaleRelay

A streamlined, self-hosted iOS sideloading portal built for **iPhone**, **widgets**, **built-in device pairing**, and **remote Tailscale auto-refreshing**.

## What's included
- **iPhone-only focus:** Companion app, LiveContainer, Apple TV, Store, and Mac-only files removed.
- **Widget App Group support:** Automatically injects `ALTAppGroups` into `Info.plist` for every non-tvOS signed app and extension. *(Keep **Use Main Profile** off when installing apps with widgets.)*
- **Built-in device pairing:** Uses the vendored `siderelay-pair` helper (`Interface/Pairing`) for USB and Wi-Fi Remote Pairing directly inside the app.

## Quick start
```bash
docker compose up -d --build
```

Open `http://127.0.0.1:18785` (override the port with `SIDERELAY_PORT`).

## Pairing & Tailscale
- **First-time pairing** must happen over either:
  - **Same local Wi-Fi/LAN** (enabled by default on Linux via `network_mode: host`), or
  - **USB** (uncomment `- /var/run/usbmuxd:/var/run/usbmuxd` in `compose.yaml`).
  - *Note:* First-time wireless pairing cannot run across networks over Tailscale because iOS requires local mDNS multicast discovery (`_remotepairing-pairable-host._tcp`).
- **Remote installs & auto-refresh:** Once paired, Tailscale handles all remote re-signing and auto-refresh over the device's `100.x.y.z` address.

## Anisette server
Both servers are ready out of the box:
- **Public fallback (default):** `https://ani.stikstore.app`
- **Local container:** `http://127.0.0.1:6969`

Switch between them anytime in **Settings → Anisette Server** using the **Use Local Container** / **Use Public Fallback** buttons, or set `SIDERELAY_ANISETTE_URL` in your environment / `compose.yaml`.
