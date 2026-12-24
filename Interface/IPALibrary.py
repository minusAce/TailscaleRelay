"""Local IPA library helpers."""

from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit
import http.client
import json
import os
import zipfile

from .InspectionIPA import icon_preview, inspect_package, package_path

IPA_BYTES = 512 * 1024 * 1024


def private_work(root):
    work = Path(root) / "signing-work"
    work.mkdir(mode=0o700, parents=True, exist_ok=True)
    return work


def https_url(value):
    parsed = urlsplit(str(value).strip())
    if parsed.scheme != "https" or not parsed.hostname or parsed.username or parsed.password:
        raise ValueError("Enter a valid HTTPS URL.")
    return parsed


def upload_archive(stream, port, size):
    if not 0 < size <= IPA_BYTES:
        raise ValueError("The IPA exceeds the supported size limit (512 MB).")
    stream.seek(0)
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=180)) as engine:
        engine.putrequest("POST", "/api/tailscalerelay/ipa/import", skip_accept_encoding=True)
        engine.putheader("Host", f"127.0.0.1:{port}")
        engine.putheader("X-TailscaleRelay-Action", "catalogue")
        engine.putheader("Content-Type", "application/octet-stream")
        engine.putheader("Content-Length", str(size))
        engine.endheaders()
        while chunk := stream.read(1024 * 1024):
            engine.send(chunk)
        response = engine.getresponse()
        body = response.read(2 * 1024 * 1024)
    if response.status != 200:
        detail = body.decode("utf-8", errors="replace").strip()
        raise ValueError(detail or "Could not import the IPA into the library.")
    return json.loads(body)


def import_build(root, port, app_path):
    source = Path(app_path)
    if not source.is_dir() or source.suffix.lower() != ".app":
        raise ValueError("Choose an iPhone or iPad .app build.")
    with TemporaryDirectory(prefix="import-build-", dir=private_work(root)) as directory:
        target = Path(directory) / "build.ipa"
        prefix = Path("Payload") / source.name
        with zipfile.ZipFile(target, "x", compression=zipfile.ZIP_DEFLATED) as archive:
            for item in sorted(source.rglob("*")):
                if item.is_symlink():
                    continue
                arcname = (prefix / item.relative_to(source)).as_posix()
                if item.is_dir():
                    archive.writestr(arcname + "/", b"")
                elif item.is_file():
                    archive.write(item, arcname)
        with target.open("rb") as stream:
            return upload_archive(stream, port, target.stat().st_size)


def library(db, root):
    rows = db.execute("""
        SELECT id, path, bundle_id, display_name, version, metadata, imported_at
        FROM ipa_packages
        WHERE removed_at IS NULL
        ORDER BY imported_at DESC
    """).fetchall()
    packages = []
    for package_id, path, bundle_id, display_name, version, metadata, imported_at in rows:
        info = json.loads(metadata or "{}")
        file_path = Path(path) if path else None
        packages.append({
            **info,
            "id": package_id,
            "bundleId": info.get("bundleId") or bundle_id or "",
            "displayName": info.get("displayName") or display_name or bundle_id or "App",
            "version": info.get("version") or version or "",
            "importedAt": imported_at,
            "available": bool(file_path and file_path.is_file()),
        })
    return packages


def inbox_state(db, root):
    folder = Path(os.environ.get("TAILSCALERELAY_IPA_INBOX_DIR", Path(root) / "IPA-Inbox"))
    rows = db.execute("""
        SELECT id, path, imported_at
        FROM ipa_packages
        WHERE removed_at IS NULL
        ORDER BY imported_at DESC
    """).fetchall()
    package_ids = []
    revision_parts = []
    if folder.is_dir():
        for entry in sorted(folder.iterdir()):
            if entry.is_file() and entry.suffix.lower() == ".ipa":
                stat = entry.stat()
                revision_parts.append(f"{entry.name}:{stat.st_size}:{stat.st_mtime_ns}")
    for package_id, path, imported_at in rows:
        if path and "inbox" in str(path).lower():
            package_ids.append(package_id)
        revision_parts.append(f"{package_id}:{imported_at}")
    return {
        "packageIds": package_ids,
        "errors": [],
        "revision": "|".join(revision_parts),
    }


def command(db, root, port, operation, first=None, second=None, third=None):
    if operation == "list":
        return {
            "packages": library(db, root),
            "sources": [],
            "inbox": inbox_state(db, root),
        }
    if operation == "inbox":
        return inbox_state(db, root)
    if operation == "inspect":
        return inspect_package(db, root, first)
    if operation == "icon":
        with TemporaryDirectory(prefix="icon-", dir=private_work(root)) as workspace:
            return icon_preview(db, root, first, Path(workspace))
    if operation == "import-build":
        return import_build(root, port, first)
    if operation == "signing-path":
        return {"path": str(package_path(db, root, first))}
    raise ValueError(f"Unsupported library operation: {operation}")
