"""Read-only checks for the first installation completed by the setup assistant."""
from pathlib import Path
import re
import time
import uuid


def verifier(db, root, mode, identifiant, bundle=None):
    uuid.UUID(identifiant)
    if mode == "native":
        row = db.execute("""
            SELECT j.status, j.error, a.id, a.device_id, a.display_name, a.installed_at, a.ipa_path,
                   a.refresh_enabled, a.profile_expires_at, a.signing_repair, c.id
            FROM jobs j JOIN apps a ON a.id = j.app_id
            LEFT JOIN apple_accounts c ON c.id = a.account_id
            WHERE j.id = ? AND j.kind = 'install'
        """, (identifiant,)).fetchone()
        if not row:
            return {"state": "missing"}
        status, error, *app = row
        if status != "done":
            if status in ("failed", "cancelled", "canceled"):
                return {"state": "failed", **({"error": error[:4096]} if error else {})}
            return {"state": "pending"}
    else:
        raise ValueError("Invalid installation destination")

    app_id, device, name, installed, ipa, auto, expiry, repair, account = app
    if not installed:
        return {"state": "missing"}
    path = root / ipa if ipa else None
    if not account:
        reason = "account"
    elif repair:
        reason = "certificate"
    elif path is None or not path.is_file():
        reason = "ipa"
    elif not auto:
        reason = "disabled"
    elif not expiry or expiry <= time.time():
        reason = "profile"
    else:
        reason = "configured"
    return {"state": "installed", "refresh": reason, "appID": app_id, "deviceID": device, "name": name}
