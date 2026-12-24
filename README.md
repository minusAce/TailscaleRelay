# TailscaleRelay

A streamlined, self-hosted iOS sideloading portal built for **iPhone**, **widgets**, **built-in device pairing**, and **remote Tailscale auto-refreshing**.

## What's included
- **Widget App Group support:** Automatically injects `ALTAppGroups` into `Info.plist` for every non-tvOS signed app and extension. *(Keep **Use Main Profile** off when installing apps with widgets.)*
- **Built-in device pairing:** Uses the vendored `tailscalerelay-pair` helper (`Interface/Pairing`) for USB and Wi-Fi Remote Pairing directly inside the app.

## Quick start
```bash
docker compose up -d --build
docker compose exec tailscalerelay cat /var/lib/tailscalerelay-secrets/portal-password; echo
```

Open `http://127.0.0.1:18785` (override the port with `TAILSCALERELAY_PORT`).

## Pairing & Tailscale
1. **Step 1 — Pair locally:** Pair your iPhone over either:
   - **Same local Wi-Fi/LAN** (enabled by default on Linux via `network_mode: host`), or
   - **USB** (uncomment `- /var/run/usbmuxd:/var/run/usbmuxd` in `compose.yaml`).
   - *Note:* First-time wireless pairing cannot run across networks over Tailscale because iOS requires local mDNS multicast discovery (`_remotepairing-pairable-host._tcp`).
2. **Step 2 — Enter Tailscale IP:** Once local pairing succeeds, TailscaleRelay prompts you for your iPhone's `100.x.y.z` Tailscale IPv4 address (or lets you keep the local address) and finishes registration.
- **Remote installs & auto-refresh:** Once paired, Tailscale handles all remote re-signing and auto-refresh over the device's `100.x.y.z` address.

## Anisette server
- **Mac-based public server (default):** `https://new.ani.sidestore.io`
- **Other working options:** `https://mac-ani.jkcoxson.com`, `https://ani.stikstore.app`
- **Optional local container (`http://127.0.0.1:6969`):** Disabled by default under the `local-anisette` Compose profile because Apple currently rejects Android-ADI `dadoum/anisette-v3-server` provisioning with HTTP 401. Start it only if needed with `docker compose --profile local-anisette up -d`.

Switch servers anytime in **Settings → Anisette Server** (and verify with **Test Connection**), or set `TAILSCALERELAY_ANISETTE_URL` in your environment / `compose.yaml`.
