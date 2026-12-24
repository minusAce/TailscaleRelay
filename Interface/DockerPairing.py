"""Built-in Remote Pairing runner using the vendored `tailscalerelay-pair` CLI."""

import http.client
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import socket
from collections import deque
import subprocess
import sys
import threading
from urllib.parse import urlencode

from . import EngineAccess

PAIR_BIN = Path(os.environ.get("TAILSCALERELAY_PAIR_BIN", Path(__file__).resolve().parents[1] / "tailscalerelay-pair"))
PAIR_ROUTE = "/api/register_device11318273670462819093"
UDID_RE = re.compile(r"[0-9A-Za-z-]{8,64}")


def available():
    return PAIR_BIN.is_file() and os.access(PAIR_BIN, os.X_OK)


def valid_ipv4(value):
    try:
        addr = ipaddress.IPv4Address(str(value).strip())
        return str(addr) if not addr.is_unspecified else None
    except ValueError:
        return None


def local_ipv4():
    override = os.environ.get("TAILSCALERELAY_PAIR_IP")
    if override and (ip := valid_ipv4(override)):
        return ip
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.connect(("192.0.2.1", 1))
            return valid_ipv4(sock.getsockname()[0])
    except OSError:
        return None


def map_register_error(status, body):
    text = body.lower()
    if status == 200:
        return "added"
    if "already" in text and ("device" in text or "added" in text or "exists" in text or "registered" in text):
        return "alreadyAdded"
    if "pairing" in text and ("invalid" in text or "reject" in text or "mismatch" in text or "wrong" in text):
        return "recordRejected"
    if "tunnel" in text or "rsd" in text:
        return "tunnelFailed"
    if "connection refused" in text or "os error 111" in text:
        return "portRefused"
    if "unreachable" in text or "timed out" in text or "timeout" in text or "refused" in text or "connect" in text:
        return "unreachable"
    return "verifyFailed"


class PairingSession:
    def __init__(self, engine_port):
        self.engine_port = engine_port
        self._lock = threading.Lock()
        self._proc = None
        self._state = {"stage": "startFailed"}
        self._record = None
        self._peer_address = None
        self._selected_address = None
        self._gen = 0

    def _set_state(self, gen, **values):
        with self._lock:
            if gen == self._gen:
                self._state = dict(values)

    def _stop_proc_locked(self):
        proc, self._proc = self._proc, None
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()

    def close(self):
        with self._lock:
            self._gen += 1
            self._stop_proc_locked()
            self._record = None
            self._peer_address = None
            self._selected_address = None
            self._state = {"stage": "startFailed"}
        return {}

    def status(self):
        with self._lock:
            return dict(self._state)

    def _register(self, gen, address):
        with self._lock:
            if gen != self._gen:
                return
            record = self._record
            target = valid_ipv4(address) if address else None
            if not target:
                target = valid_ipv4(self._selected_address) or valid_ipv4(self._peer_address)
        if not record:
            self._set_state(gen, stage="startFailed")
            return
        if not target:
            self._set_state(gen, stage="addressRequired")
            return
        self._set_state(gen, stage="verifying")
        payload = urlencode({"ip": target, "pairing_blob_b64": record})
        try:
            auth_headers = EngineAccess.headers()
        except (OSError, ValueError) as exc:
            print(f"tailscalerelay-pair: could not read engine credential: {exc}", file=sys.stderr, flush=True)
            self._set_state(gen, stage="startFailed")
            return
        headers = {
            "Accept": "application/json",
            "Content-Type": "application/x-www-form-urlencoded",
            "Host": f"127.0.0.1:{self.engine_port}",
            **auth_headers,
        }
        try:
            conn = http.client.HTTPConnection("127.0.0.1", self.engine_port, timeout=45)
            try:
                conn.request("POST", PAIR_ROUTE, payload, headers)
                resp = conn.getresponse()
                body = resp.read(64 * 1024).decode("utf-8", errors="replace")
            finally:
                conn.close()
            stage = map_register_error(resp.status, body)
            if stage != "added":
                print(f"tailscalerelay-pair: register {target} -> HTTP {resp.status} ({stage}): {body[:300]}", file=sys.stderr, flush=True)
        except (OSError, http.client.HTTPException) as exc:
            print(f"tailscalerelay-pair: register {target} failed: {exc}", file=sys.stderr, flush=True)
            stage = "unreachable"
        self._set_state(gen, stage=stage)

    def _drain_stderr(self, proc, buf):
        if not proc.stderr:
            return
        for raw in proc.stderr:
            line = raw.strip()
            if line:
                buf.append(line)

    def _watch(self, gen, proc, stderr_buf):
        try:
            for raw in proc.stdout:
                with self._lock:
                    if gen != self._gen:
                        break
                raw = raw.strip()
                if not raw:
                    continue
                try:
                    event = json.loads(raw)
                except ValueError:
                    continue
                stage = event.get("stage")
                if stage == "record":
                    record = event.get("record")
                    peer = valid_ipv4(event.get("address")) if event.get("address") else None
                    with self._lock:
                        if gen != self._gen:
                            break
                        self._record = record
                        self._peer_address = peer
                        self._state = {"stage": "pairedChooseAddress", "peerAddress": peer}
                    return
                if stage == "wifiCode":
                    self._set_state(gen, stage="wifiCode", code=str(event.get("code", "")))
                elif isinstance(stage, str):
                    self._set_state(gen, stage=stage)
            with self._lock:
                if gen != self._gen:
                    return
                cur = self._state.get("stage")
                if cur in ("starting", "usbConnect", "usbApprove", "usbConfirm", "wifiWait", "wifiConnected", "wifiCode"):
                    detail = " | ".join(stderr_buf)
                    if detail:
                        print(f"tailscalerelay-pair exited unexpectedly: {detail}", file=sys.stderr, flush=True)
                    self._state = {"stage": "startFailed"}
        finally:
            with self._lock:
                if self._proc is proc:
                    self._proc = None

    def start(self, data):
        if not available():
            return {"stage": "startFailed"}
        mode = data.get("mode")
        selected = str(data.get("address") or "").strip()
        if selected and not valid_ipv4(selected):
            return {"stage": "invalidSelection"}
        if mode == "usb":
            udid = str(data.get("device") or "").strip()
            if not UDID_RE.fullmatch(udid):
                return {"stage": "usbUnavailable"}
            sub = "usb-simple" if data.get("simplifiedUSB") == "1" else "usb"
            label = f"TailscaleRelay-{secrets.token_hex(4)}"
            args = [str(PAIR_BIN), sub, udid, label]
        elif mode == "wifi":
            host_ip = local_ipv4()
            if not host_ip:
                return {"stage": "wifiNoNetwork"}
            print(f"tailscalerelay-pair: advertising Wi-Fi pairing on {host_ip} (target after pairing: {selected or 'peer'})", file=sys.stderr, flush=True)
            args = [str(PAIR_BIN), "wifi", host_ip]
        else:
            return {"stage": "invalidSelection"}

        with self._lock:
            self._gen += 1
            gen = self._gen
            self._stop_proc_locked()
            self._record = None
            self._peer_address = None
            self._selected_address = selected or None
            self._state = {"stage": "starting"}
            try:
                proc = subprocess.Popen(
                    args,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    bufsize=1,
                )
            except OSError as exc:
                print(f"tailscalerelay-pair failed to start: {exc}", file=sys.stderr, flush=True)
                self._state = {"stage": "startFailed"}
                return dict(self._state)
            self._proc = proc
        stderr_buf = deque(maxlen=10)
        threading.Thread(target=self._drain_stderr, args=(proc, stderr_buf), daemon=True).start()
        threading.Thread(target=self._watch, args=(gen, proc, stderr_buf), daemon=True).start()
        return {"stage": "starting"}

    def retry(self, data):
        selected = str(data.get("address") or "").strip()
        if selected and not valid_ipv4(selected):
            return {"stage": "invalidSelection"}
        with self._lock:
            if not self._record:
                return self.start(data)
            self._gen += 1
            gen = self._gen
            self._selected_address = selected or None
            self._state = {"stage": "verifying"}
        threading.Thread(target=self._register, args=(gen, selected or None), daemon=True).start()
        return {"stage": "verifying"}


def handle(session, action, data):
    if action == "startPairing":
        return session.start(data)
    if action == "pairingStatus":
        return session.status()
    if action == "retryPairing":
        return session.retry(data)
    if action == "closePairing":
        return session.close()
    return {"stage": "startFailed"}
